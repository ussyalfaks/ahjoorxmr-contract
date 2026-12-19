//! #1297: Read-only pre-flight for `contribute`.
//!
//! `evaluate` walks the same checks as `contribute`, in the same order, and
//! returns the first one that would fail instead of panicking, so front ends
//! can explain a rejection before the member signs anything.

use crate::types::ContributeCheck;
use crate::{
    bans, charter, cycle_limit, hardship, insurance_pricing, internals, DataKey, DataKey2,
    DataKey3, DataKey4, GroupStatus,
};
use soroban_sdk::{token, Address, Env, Map, Vec};

fn is_contract_paused(env: &Env) -> bool {
    let local: bool = env
        .storage()
        .instance()
        .get(&DataKey::Paused)
        .or(env.storage().instance().get(&DataKey::IsPaused))
        .unwrap_or(false);
    local || internals::is_globally_paused(env)
}

pub(crate) fn evaluate(
    env: &Env,
    member: &Address,
    amount: i128,
    token_addr: &Address,
) -> ContributeCheck {
    if !env.storage().instance().has(&DataKey::Members) {
        return ContributeCheck::NotAMember;
    }
    if is_contract_paused(env) {
        return ContributeCheck::ContractPaused;
    }
    if cycle_limit::is_completed(env) {
        return ContributeCheck::GroupCompleted;
    }
    if env
        .storage()
        .instance()
        .get::<_, bool>(&DataKey3::IsFrozen)
        .unwrap_or(false)
    {
        return ContributeCheck::GroupFrozen;
    }

    let now = env.ledger().timestamp();
    let start_at: u64 = env
        .storage()
        .instance()
        .get(&DataKey4::StartAt)
        .unwrap_or(now);
    if now < start_at {
        return ContributeCheck::GroupNotYetActive;
    }
    let status: GroupStatus = env
        .storage()
        .instance()
        .get(&DataKey2::GroupStatus)
        .unwrap_or(GroupStatus::Active);
    if status == GroupStatus::Dissolved {
        return ContributeCheck::GroupDissolved;
    }
    if amount <= 0 {
        return ContributeCheck::InvalidAmount;
    }

    // Round window (soft deadline + grace period).
    let use_timestamp: bool = env
        .storage()
        .instance()
        .get(&DataKey2::UseTimestampSchedule)
        .unwrap_or(false);
    let deadline: Option<u64> = if use_timestamp {
        env.storage().instance().get(&DataKey::RoundDeadlineTimestamp)
    } else {
        env.storage().instance().get(&DataKey::RoundDeadline)
    };
    let grace: u64 = env
        .storage()
        .instance()
        .get(&DataKey3::GracePeriodSeconds)
        .unwrap_or(0);
    match deadline {
        Some(d) if now <= d.saturating_add(grace) => {}
        _ => return ContributeCheck::ContributionWindowClosed,
    }

    let exited: Vec<Address> = env
        .storage()
        .instance()
        .get(&DataKey::ExitedMembers)
        .unwrap_or(Vec::new(env));
    if exited.contains(member) {
        return ContributeCheck::MemberExited;
    }
    let members: Vec<Address> = env
        .storage()
        .instance()
        .get(&DataKey::Members)
        .unwrap_or(Vec::new(env));
    if !members.contains(member) {
        // Banned addresses are never members; report the more specific reason.
        if bans::is_banned(env, member) {
            return ContributeCheck::MemberBanned;
        }
        return ContributeCheck::NotAMember;
    }
    if let Some(c) = charter::get_charter(env) {
        if charter::acknowledged_version(env, member) != c.version {
            return ContributeCheck::CharterNotAcknowledged;
        }
    }
    let paid: Vec<Address> = env
        .storage()
        .instance()
        .get(&DataKey::PaidMembers)
        .unwrap_or(Vec::new(env));
    if paid.contains(member) {
        return ContributeCheck::AlreadyContributed;
    }

    // Token checks.
    let approved: Vec<Address> = env
        .storage()
        .instance()
        .get(&DataKey::ApprovedTokens)
        .unwrap_or(Vec::new(env));
    if !approved.contains(token_addr) {
        return ContributeCheck::TokenNotApproved;
    }
    if let Some(wl) = env
        .storage()
        .instance()
        .get::<DataKey2, Address>(&DataKey2::TokenWhitelistContract)
    {
        let client = ahjoor_token_whitelist::TokenWhitelistClient::new(env, &wl);
        if !client.is_token_allowed_for_contract(&env.current_contract_address(), token_addr) {
            return ContributeCheck::TokenNotWhitelisted;
        }
    }

    let base_token: Option<Address> = env.storage().instance().get(&DataKey::Token);
    let amount_to_transfer = if base_token.as_ref() == Some(token_addr) {
        amount
    } else {
        let rates: Map<Address, i128> = env
            .storage()
            .instance()
            .get(&DataKey::ExchangeRates)
            .unwrap_or(Map::new(env));
        match rates.get(token_addr.clone()) {
            Some(rate) if rate > 0 => (amount * 10_000_000) / rate,
            _ => return ContributeCheck::ExchangeRateNotSet,
        }
    };

    let limits: Map<Address, i128> = env
        .storage()
        .instance()
        .get(&DataKey::TokenLimits)
        .unwrap_or(Map::new(env));
    if let Some(limit) = limits.get(token_addr.clone()) {
        if amount_to_transfer > limit {
            return ContributeCheck::ExceedsTokenLimit;
        }
    }

    // Balance: contribution + insurance deduction (+ pending reinstatement fee
    // when it is paid in the same token).
    let rate_bps = insurance_pricing::member_rate_bps(env, member);
    let mut needed = amount_to_transfer + (amount_to_transfer * rate_bps as i128) / 10_000;
    let pending_fee: Vec<Address> = env
        .storage()
        .instance()
        .get(&DataKey2::PendingReinstatementFee)
        .unwrap_or(Vec::new(env));
    if pending_fee.contains(member) && base_token.as_ref() == Some(token_addr) {
        needed += env
            .storage()
            .instance()
            .get::<_, i128>(&DataKey2::ReinstatementFee)
            .unwrap_or(0);
    }
    if token::Client::new(env, token_addr).balance(member) < needed {
        return ContributeCheck::InsufficientBalance;
    }

    // Remaining requirement for this round (tiers + hardship reductions).
    let base_amount: i128 = env
        .storage()
        .instance()
        .get(&DataKey::ContributionAmt)
        .unwrap_or(0);
    let tiers: Map<Address, u32> = env
        .storage()
        .instance()
        .get(&DataKey2::MemberTiers)
        .unwrap_or(Map::new(env));
    let tier_bps = tiers.get(member.clone()).unwrap_or(10_000);
    let round: u32 = env
        .storage()
        .instance()
        .get(&DataKey::CurrentRound)
        .unwrap_or(0);
    let required = hardship::required_for(env, member, round, (base_amount * tier_bps as i128) / 10_000);
    let contributions: Map<Address, i128> = env
        .storage()
        .instance()
        .get(&DataKey::MemberContributions)
        .unwrap_or(Map::new(env));
    let already = contributions.get(member.clone()).unwrap_or(0);
    if amount > required - already {
        return ContributeCheck::ExceedsRemainingContribution;
    }

    ContributeCheck::Ok
}
