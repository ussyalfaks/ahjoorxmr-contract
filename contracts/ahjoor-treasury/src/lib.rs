#![no_std]
//! Protocol fee treasury.
//!
//! Every Ahjoor contract can point its fee recipient at this contract, so
//! fees from all of them land in one balance instead of accruing separately.
//! The admin configures a distribution (recipients + basis points summing to
//! 10 000) and anyone can call `distribute(token, caller)` to pay out the
//! treasury's full balance of `token` according to it. Distribution changes
//! are timelocked: `set_distribution` proposes the new shares and they take
//! effect only after the configured delay.
//!
//! Rounding: each share is `balance * bps / 10_000` (floored); the dust left
//! over goes to the last recipient so the treasury is fully drained.

use soroban_sdk::{
    contract, contracterror, contractevent, contractimpl, contracttype, panic_with_error, token,
    Address, Env, Vec,
};

pub const BPS_DENOMINATOR: u32 = 10_000;
/// Upper bound on recipients so `distribute` has a bounded cost.
pub const MAX_RECIPIENTS: u32 = 20;
/// Upper bound on the keeper reward (5%).
pub const MAX_KEEPER_REWARD_BPS: u32 = 500;
/// Keeper reward is disabled unless the admin opts in.
pub const DEFAULT_KEEPER_REWARD_BPS: u32 = 0;
/// Default distribution timelock delay (~24h at 5s ledgers).
pub const DEFAULT_DISTRIBUTION_DELAY_LEDGERS: u32 = 17_280;
/// Hard cap on a single distribution history page.
pub const MAX_HISTORY_LIMIT: u32 = 100;

const INSTANCE_TTL_THRESHOLD: u32 = 17_280 * 30;
const INSTANCE_TTL_BUMP: u32 = 17_280 * 60;
const PERSISTENT_TTL_THRESHOLD: u32 = 17_280 * 30;
const PERSISTENT_TTL_BUMP: u32 = 17_280 * 60;

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum TreasuryError {
    AlreadyInitialized = 1,
    NotInitialized = 2,
    Unauthorized = 3,
    /// Distribution is empty or exceeds `MAX_RECIPIENTS`.
    InvalidRecipientCount = 4,
    /// A share has 0 bps.
    ZeroShare = 5,
    /// Shares do not sum to exactly 10 000 bps.
    InvalidBpsTotal = 6,
    /// The same recipient appears twice.
    DuplicateRecipient = 7,
    /// `distribute` called before a distribution was configured.
    DistributionNotSet = 8,
    /// The treasury holds none of the token.
    NothingToDistribute = 9,
    /// The treasury itself cannot be a recipient.
    TreasuryAsRecipient = 10,
    /// No distribution change is currently pending.
    NoPendingDistribution = 11,
    /// The pending distribution change's timelock has not elapsed yet.
    DistributionChangeNotReady = 12,
    /// Keeper reward bps exceeds `MAX_KEEPER_REWARD_BPS`.
    KeeperRewardBpsExceedsMaximum = 13,
    /// Minimum distribution balance cannot be negative.
    InvalidMinimumBalance = 14,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Share {
    pub recipient: Address,
    pub bps: u32,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingDistribution {
    pub shares: Vec<Share>,
    pub effective_ledger: u32,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DistributionHistoryEntry {
    pub token: Address,
    pub total: i128,
    pub ledger: u32,
}

pub type DistributionRecord = DistributionHistoryEntry;

#[contracttype]
#[derive(Clone)]
enum DataKey {
    Admin,
    PendingAdmin,
    Distribution,
    PendingDistribution,
    DistributionDelayLedgers,
    KeeperRewardBps,
    MinDistributionBalance,
    DistributionHistory(Address),
    /// Per-token share list overriding the default `Distribution`.
    TokenDistribution(Address),
}

#[contractevent(topics = ["distribution_proposed"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DistributionProposed {
    pub admin: Address,
    pub shares: Vec<Share>,
    pub effective_ledger: u32,
}

#[contractevent(topics = ["distribution_cancelled"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DistributionCancelled {
    pub admin: Address,
}

#[contractevent(topics = ["distribution_set"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DistributionSet {
    pub admin: Address,
    pub shares: Vec<Share>,
}

#[contractevent(topics = ["token_distribution_set"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TokenDistributionSet {
    pub admin: Address,
    #[topic]
    pub token: Address,
    pub shares: Vec<Share>,
}

#[contractevent(topics = ["token_distribution_cleared"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TokenDistributionCleared {
    pub admin: Address,
    #[topic]
    pub token: Address,
}

#[contractevent(topics = ["fees_distributed"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FeesDistributed {
    #[topic]
    pub token: Address,
    pub total: i128,
}

#[contractevent(topics = ["keeper_reward_paid"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeeperRewardPaid {
    #[topic]
    pub token: Address,
    #[topic]
    pub keeper: Address,
    pub amount: i128,
}

#[contractevent(topics = ["fee_payout"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FeePayout {
    #[topic]
    pub token: Address,
    #[topic]
    pub recipient: Address,
    pub amount: i128,
}

#[contract]
pub struct TreasuryContract;

#[contractimpl]
impl TreasuryContract {
    pub fn initialize(env: Env, admin: Address) {
        if env.storage().instance().has(&DataKey::Admin) {
            panic_with_error!(&env, TreasuryError::AlreadyInitialized);
        }
        env.storage().instance().set(&DataKey::Admin, &admin);
        Self::bump(&env);
    }

    /// Admin-configurable timelock delay (in ledgers) before a proposed
    /// distribution change takes effect.
    pub fn set_distribution_delay_ledgers(env: Env, admin: Address, delay_ledgers: u32) {
        Self::require_admin(&env, &admin);
        env.storage()
            .instance()
            .set(&DataKey::DistributionDelayLedgers, &delay_ledgers);
        Self::bump(&env);
    }

    pub fn get_distribution_delay_ledgers(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::DistributionDelayLedgers)
            .unwrap_or(DEFAULT_DISTRIBUTION_DELAY_LEDGERS)
    }

    /// Alias for `set_distribution_delay_ledgers`.
    pub fn set_distribution_delay(env: Env, admin: Address, delay_ledgers: u32) {
        Self::set_distribution_delay_ledgers(env, admin, delay_ledgers);
    }

    /// Alias for `get_distribution_delay_ledgers`.
    pub fn get_distribution_delay(env: Env) -> u32 {
        Self::get_distribution_delay_ledgers(env)
    }

    /// Proposes a new distribution. Shares must be non-empty, distinct,
    /// non-zero and sum to exactly 10 000 bps. The change does not take
    /// effect until `execute_distribution_change` after the configured delay.
    pub fn set_distribution(env: Env, admin: Address, shares: Vec<Share>) {
        Self::require_admin(&env, &admin);
        Self::validate_shares(&env, &shares);
        let effective_ledger = env
            .ledger()
            .sequence()
            .saturating_add(Self::get_distribution_delay_ledgers(env.clone()));
        let pending = PendingDistribution {
            shares: shares.clone(),
            effective_ledger,
        };
        env.storage()
            .instance()
            .set(&DataKey::PendingDistribution, &pending);
        Self::bump(&env);
        DistributionProposed {
            admin,
            shares,
            effective_ledger,
        }
        .publish(&env);
    }

    pub fn get_pending_distribution(env: Env) -> Option<PendingDistribution> {
        env.storage().instance().get(&DataKey::PendingDistribution)
    }

    /// Cancels a pending distribution change. Admin only.
    pub fn cancel_distribution_change(env: Env, admin: Address) {
        Self::require_admin(&env, &admin);
        if !env.storage().instance().has(&DataKey::PendingDistribution) {
            panic_with_error!(&env, TreasuryError::NoPendingDistribution);
        }
        env.storage()
            .instance()
            .remove(&DataKey::PendingDistribution);
        Self::bump(&env);
        DistributionCancelled { admin }.publish(&env);
    }

    /// Alias for `cancel_distribution_change`.
    pub fn cancel_distribution(env: Env, admin: Address) {
        Self::cancel_distribution_change(env, admin);
    }

    /// Applies a pending distribution change once its timelock has elapsed.
    /// Permissionless: anyone may execute it once ready.
    pub fn execute_distribution_change(env: Env) {
        let pending: PendingDistribution = env
            .storage()
            .instance()
            .get(&DataKey::PendingDistribution)
            .unwrap_or_else(|| panic_with_error!(&env, TreasuryError::NoPendingDistribution));
        if env.ledger().sequence() < pending.effective_ledger {
            panic_with_error!(&env, TreasuryError::DistributionChangeNotReady);
        }
        env.storage()
            .instance()
            .set(&DataKey::Distribution, &pending.shares);
        env.storage()
            .instance()
            .remove(&DataKey::PendingDistribution);
        Self::bump(&env);
        let admin = Self::get_admin(env.clone());
        DistributionSet {
            admin,
            shares: pending.shares,
        }
        .publish(&env);
    }

    /// Alias for `execute_distribution_change`.
    pub fn apply_distribution_change(env: Env) {
        Self::execute_distribution_change(env);
    }

    /// Alias for `execute_distribution_change`.
    pub fn execute_distribution(env: Env) {
        Self::execute_distribution_change(env);
    }

    pub fn get_distribution(env: Env) -> Vec<Share> {
        env.storage()
            .instance()
            .get(&DataKey::Distribution)
            .unwrap_or_else(|| Vec::new(&env))
    }

    /// Sets a share list used for `token` instead of the default distribution.
    /// Same validation rules as `set_distribution`.
    pub fn set_token_distribution(env: Env, admin: Address, token: Address, shares: Vec<Share>) {
        Self::require_admin(&env, &admin);
        Self::validate_shares(&env, &shares);
        env.storage()
            .persistent()
            .set(&DataKey::TokenDistribution(token.clone()), &shares);
        Self::bump(&env);
        TokenDistributionSet {
            admin,
            token,
            shares,
        }
        .publish(&env);
    }

    /// Removes the per-token override so `token` falls back to the default.
    pub fn clear_token_distribution(env: Env, admin: Address, token: Address) {
        Self::require_admin(&env, &admin);
        env.storage()
            .persistent()
            .remove(&DataKey::TokenDistribution(token.clone()));
        Self::bump(&env);
        TokenDistributionCleared { admin, token }.publish(&env);
    }

    /// The per-token override for `token`, if one is set.
    pub fn get_token_distribution(env: Env, token: Address) -> Option<Vec<Share>> {
        env.storage()
            .persistent()
            .get(&DataKey::TokenDistribution(token))
    }

    /// The share list that applies to `token`: its override when present,
    /// otherwise the default distribution (empty if neither is set).
    pub fn get_effective_distribution(env: Env, token: Address) -> Vec<Share> {
        Self::effective_shares(&env, &token).unwrap_or_else(|| Vec::new(&env))
    }

    /// Admin sets the keeper reward (bps of the distributed balance) paid to
    /// the caller of `distribute`. 0 disables the reward. Bounded by
    /// `MAX_KEEPER_REWARD_BPS`.
    pub fn set_keeper_reward_bps(env: Env, admin: Address, bps: u32) {
        Self::require_admin(&env, &admin);
        if bps > MAX_KEEPER_REWARD_BPS {
            panic_with_error!(&env, TreasuryError::KeeperRewardBpsExceedsMaximum);
        }
        env.storage()
            .instance()
            .set(&DataKey::KeeperRewardBps, &bps);
        Self::bump(&env);
    }

    pub fn get_keeper_reward_bps(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::KeeperRewardBps)
            .unwrap_or(DEFAULT_KEEPER_REWARD_BPS)
    }

    /// Minimum balance threshold below which `distribute` is a no-op.
    pub fn set_min_distribution_balance(env: Env, admin: Address, min_balance: i128) {
        Self::require_admin(&env, &admin);
        if min_balance < 0 {
            panic_with_error!(&env, TreasuryError::InvalidMinimumBalance);
        }
        env.storage()
            .instance()
            .set(&DataKey::MinDistributionBalance, &min_balance);
        Self::bump(&env);
    }

    pub fn get_min_distribution_balance(env: Env) -> i128 {
        env.storage()
            .instance()
            .get(&DataKey::MinDistributionBalance)
            .unwrap_or(0)
    }

    /// Alias for `set_min_distribution_balance`.
    pub fn set_min_distribute_balance(env: Env, admin: Address, min_balance: i128) {
        Self::set_min_distribution_balance(env, admin, min_balance);
    }

    /// Alias for `get_min_distribution_balance`.
    pub fn get_min_distribute_balance(env: Env) -> i128 {
        Self::get_min_distribution_balance(env)
    }

    /// Permissionless: pays the keeper reward (if configured) to `caller`
    /// first, then pays out the rest of the treasury's balance of `token`
    /// according to the configured distribution. Returns the amount paid out,
    /// or 0 when below the configured minimum balance threshold.
    pub fn distribute(env: Env, token: Address, caller: Address) -> i128 {
        let shares: Vec<Share> = Self::effective_shares(&env, &token)
            .unwrap_or_else(|| panic_with_error!(&env, TreasuryError::DistributionNotSet));

        let this = env.current_contract_address();
        let client = token::Client::new(&env, &token);
        let total = client.balance(&this);

        if total < Self::get_min_distribution_balance(env.clone()) {
            return 0;
        }
        if total <= 0 {
            panic_with_error!(&env, TreasuryError::NothingToDistribute);
        }

        let keeper_reward_bps = Self::get_keeper_reward_bps(env.clone());
        let keeper_reward = total * keeper_reward_bps as i128 / BPS_DENOMINATOR as i128;
        if keeper_reward > 0 {
            client.transfer(&this, &caller, &keeper_reward);
            KeeperRewardPaid {
                token: token.clone(),
                keeper: caller,
                amount: keeper_reward,
            }
            .publish(&env);
        }
        let distributable = total - keeper_reward;

        let last = shares.len() - 1;
        let mut paid: i128 = 0;
        for (i, share) in shares.iter().enumerate() {
            let amount = if i as u32 == last {
                distributable - paid
            } else {
                distributable * share.bps as i128 / BPS_DENOMINATOR as i128
            };
            if amount > 0 {
                client.transfer(&this, &share.recipient, &amount);
                FeePayout {
                    token: token.clone(),
                    recipient: share.recipient.clone(),
                    amount,
                }
                .publish(&env);
            }
            paid += amount;
        }

        Self::record_distribution(&env, &token, total);
        Self::bump(&env);
        FeesDistributed { token, total }.publish(&env);
        total
    }

    /// Paginated view of past distributions for `token`, oldest first.
    pub fn get_distribution_history(
        env: Env,
        token: Address,
        start: u32,
        limit: u32,
    ) -> Vec<DistributionHistoryEntry> {
        let history: Vec<DistributionHistoryEntry> = env
            .storage()
            .persistent()
            .get(&DataKey::DistributionHistory(token))
            .unwrap_or_else(|| Vec::new(&env));
        let len = history.len();
        let mut out = Vec::new(&env);
        if start >= len || limit == 0 {
            return out;
        }
        let effective_limit = if limit > MAX_HISTORY_LIMIT {
            MAX_HISTORY_LIMIT
        } else {
            limit
        };
        let end = start.saturating_add(effective_limit).min(len);
        let mut i = start;
        while i < end {
            if let Some(entry) = history.get(i) {
                out.push_back(entry);
            }
            i += 1;
        }
        out
    }

    /// Preview of what `distribute(token, caller)` would pay each recipient
    /// now, excluding any keeper reward.
    pub fn preview_distribution(env: Env, token: Address) -> Vec<(Address, i128)> {
        let shares = Self::get_effective_distribution(env.clone(), token.clone());
        let mut out = Vec::new(&env);
        if shares.is_empty() {
            return out;
        }
        let total = token::Client::new(&env, &token).balance(&env.current_contract_address());
        let last = shares.len() - 1;
        let mut paid: i128 = 0;
        for (i, share) in shares.iter().enumerate() {
            let amount = if i as u32 == last {
                total - paid
            } else {
                total * share.bps as i128 / BPS_DENOMINATOR as i128
            };
            paid += amount;
            out.push_back((share.recipient, amount));
        }
        out
    }

    // ── admin rotation (two-step) ───────────────────────────────────────────

    pub fn propose_admin(env: Env, admin: Address, new_admin: Address) {
        Self::require_admin(&env, &admin);
        env.storage()
            .instance()
            .set(&DataKey::PendingAdmin, &new_admin);
        Self::bump(&env);
    }

    pub fn accept_admin(env: Env, new_admin: Address) {
        new_admin.require_auth();
        let pending: Option<Address> = env.storage().instance().get(&DataKey::PendingAdmin);
        if pending != Some(new_admin.clone()) {
            panic_with_error!(&env, TreasuryError::Unauthorized);
        }
        env.storage().instance().set(&DataKey::Admin, &new_admin);
        env.storage().instance().remove(&DataKey::PendingAdmin);
        Self::bump(&env);
    }

    pub fn get_admin(env: Env) -> Address {
        env.storage()
            .instance()
            .get(&DataKey::Admin)
            .unwrap_or_else(|| panic_with_error!(&env, TreasuryError::NotInitialized))
    }

    // ── internals ────────────────────────────────────────────────────────────

    fn effective_shares(env: &Env, token: &Address) -> Option<Vec<Share>> {
        let key = DataKey::TokenDistribution(token.clone());
        if let Some(shares) = env.storage().persistent().get::<_, Vec<Share>>(&key) {
            env.storage()
                .persistent()
                .extend_ttl(&key, INSTANCE_TTL_THRESHOLD, INSTANCE_TTL_BUMP);
            return Some(shares);
        }
        env.storage().instance().get(&DataKey::Distribution)
    }

    fn require_admin(env: &Env, caller: &Address) {
        caller.require_auth();
        if *caller != Self::get_admin(env.clone()) {
            panic_with_error!(env, TreasuryError::Unauthorized);
        }
    }

    fn validate_shares(env: &Env, shares: &Vec<Share>) {
        let n = shares.len();
        if n == 0 || n > MAX_RECIPIENTS {
            panic_with_error!(env, TreasuryError::InvalidRecipientCount);
        }
        let this = env.current_contract_address();
        let mut total: u32 = 0;
        for i in 0..n {
            let s = shares.get_unchecked(i);
            if s.bps == 0 {
                panic_with_error!(env, TreasuryError::ZeroShare);
            }
            if s.recipient == this {
                panic_with_error!(env, TreasuryError::TreasuryAsRecipient);
            }
            for j in (i + 1)..n {
                if shares.get_unchecked(j).recipient == s.recipient {
                    panic_with_error!(env, TreasuryError::DuplicateRecipient);
                }
            }
            total = total.saturating_add(s.bps);
        }
        if total != BPS_DENOMINATOR {
            panic_with_error!(env, TreasuryError::InvalidBpsTotal);
        }
    }

    fn record_distribution(env: &Env, token: &Address, total: i128) {
        let key = DataKey::DistributionHistory(token.clone());
        let mut history: Vec<DistributionHistoryEntry> = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| Vec::new(env));
        history.push_back(DistributionHistoryEntry {
            token: token.clone(),
            total,
            ledger: env.ledger().sequence(),
        });
        env.storage().persistent().set(&key, &history);
        env.storage()
            .persistent()
            .extend_ttl(&key, PERSISTENT_TTL_THRESHOLD, PERSISTENT_TTL_BUMP);
    }

    fn bump(env: &Env) {
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_TTL_THRESHOLD, INSTANCE_TTL_BUMP);
    }
}

#[cfg(test)]
mod test;
