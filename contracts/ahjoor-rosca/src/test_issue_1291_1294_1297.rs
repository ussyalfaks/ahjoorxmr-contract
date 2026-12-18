#![cfg(test)]
//! #1294 proposal discussion hash, #1291 credit-score-priced insurance,
//! #1297 `can_contribute` pre-flight.
use super::*;
use crate::errors::{Error, ExtError, ExtError2, ExtError3, ExtError4};
use soroban_sdk::{
    testutils::{Address as _, Events, Ledger},
    token, Address, BytesN, Env, IntoVal, Map, String, Symbol, TryFromVal, Val, Vec,
};

struct Setup<'a> {
    env: Env,
    client: AhjoorContractClient<'a>,
    admin: Address,
    token: Address,
    members: Vec<Address>,
}

fn setup<'a>() -> Setup<'a> {
    let env = Env::default();
    env.mock_all_auths();
    let contract_id = env.register(AhjoorContract, ());
    let client = AhjoorContractClient::new(&env, &contract_id);
    let admin = Address::generate(&env);
    let token = env.register_stellar_asset_contract_v2(admin.clone()).address();
    let token_admin = token::StellarAssetClient::new(&env, &token);
    let mut members = Vec::new(&env);
    for _ in 0..3 {
        let m = Address::generate(&env);
        token_admin.mint(&m, &10_000);
        members.push_back(m);
    }
    client.init(
        &admin,
        &members,
        &100,
        &token,
        &3_600,
        &RoscaConfig {
            strategy: PayoutStrategy::RoundRobin,
            custom_order: None,
            penalty_amount: 0,
            exit_penalty_bps: 0,
            collective_goal: None,
            member_goals: None,
            fee_bps: 0,
            fee_recipient: None,
            max_defaults: 3,
            grace_period_ledgers: 0,
            use_timestamp_schedule: false,
            round_duration_seconds: 0,
            max_members: None,
            skip_fee: 0,
            max_skips_per_cycle: 0,
            voting_mode: VotingMode::Equal,
            late_fee_bps: 0,
            grace_period_seconds: 0,
            auction_enabled: false,
            auction_window_ledgers: 0,
            randomize_payout_order: false,
            reserve_enabled: false,
            reserve_contribution_bps: 0,
        },
        &None,
    );
    Setup { env, client, admin, token, members }
}

fn hash(env: &Env, b: u8) -> BytesN<32> {
    BytesN::from_array(env, &[b; 32])
}

// ── #1294: proposal discussion hash ─────────────────────────────────────────

fn last_proposal_created_hash(env: &Env) -> Option<Option<BytesN<32>>> {
    let topic: Vec<Val> = (Symbol::new(env, "proposal_created"),).into_val(env);
    let mut found = None;
    for e in env.events().all().iter() {
        if e.1 == topic {
            let data: Map<Symbol, Val> = Map::try_from_val(env, &e.2).unwrap();
            let v = data.get(Symbol::new(env, "discussion_hash")).unwrap();
            found = Some(Option::<BytesN<32>>::try_from_val(env, &v).unwrap());
        }
    }
    found
}

#[test]
fn test_proposal_with_discussion_hash_exposed_in_view_and_event() {
    let s = setup();
    let m0 = s.members.get(0).unwrap();
    let h = hash(&s.env, 9);
    let id = s.client.create_proposal_with_discussion(
        &m0,
        &ProposalType::RuleChange,
        &String::from_str(&s.env, "Change meeting day"),
        &m0,
        &86_400,
        &None,
        &Some(h.clone()),
    );
    assert_eq!(last_proposal_created_hash(&s.env), Some(Some(h.clone())));
    assert_eq!(s.client.get_proposal(&id).unwrap().discussion_hash, Some(h.clone()));
    assert_eq!(s.client.get_proposal_discussion_hash(&id), Some(h));
}

#[test]
fn test_proposal_without_discussion_hash() {
    let s = setup();
    let m0 = s.members.get(0).unwrap();
    s.client.create_proposal(
        &m0,
        &ProposalType::RuleChange,
        &String::from_str(&s.env, "No link"),
        &m0,
        &86_400,
        &None,
    );
    // Events are per-invocation: check before any further client call.
    assert_eq!(last_proposal_created_hash(&s.env), Some(None));
    let id = s.client.get_proposal_counter() - 1;
    assert_eq!(s.client.get_proposal(&id).unwrap().discussion_hash, None);
    assert_eq!(s.client.get_proposal_discussion_hash(&id), None);

    let id2 = s.client.create_proposal_with_discussion(
        &m0,
        &ProposalType::RuleChange,
        &String::from_str(&s.env, "Explicit none"),
        &m0,
        &86_400,
        &None,
        &None,
    );
    assert_eq!(s.client.get_proposal_discussion_hash(&id2), None);
    // Unknown proposal id.
    assert_eq!(s.client.get_proposal_discussion_hash(&999), None);
}

#[test]
fn test_discussion_proposal_requires_membership() {
    let s = setup();
    let outsider = Address::generate(&s.env);
    let res = s.client.try_create_proposal_with_discussion(
        &outsider,
        &ProposalType::RuleChange,
        &String::from_str(&s.env, "x"),
        &outsider,
        &86_400,
        &None,
        &Some(hash(&s.env, 1)),
    );
    assert_eq!(res.unwrap_err().unwrap(), Error::OnlyMembersAllowed.into());
}

// ── #1291: credit-score-priced insurance ────────────────────────────────────

fn band(min_score: i128, multiplier_bps: u32) -> InsuranceScoreBand {
    InsuranceScoreBand { min_score, multiplier_bps }
}

#[test]
fn test_insurance_rate_defaults_to_zero_and_base_rate() {
    let s = setup();
    let m0 = s.members.get(0).unwrap();
    assert_eq!(s.client.get_insurance_contribution_bps(), 0);
    assert_eq!(s.client.get_member_insurance_rate(&m0), 0);
    s.client.set_insurance_contribution_bps(&s.admin, &200);
    assert_eq!(s.client.get_insurance_contribution_bps(), 200);
    // No bands → base rate.
    assert_eq!(s.client.get_member_insurance_rate(&m0), 200);
}

#[test]
fn test_insurance_rate_uses_member_band() {
    let s = setup();
    let m0 = s.members.get(0).unwrap();
    s.client.set_insurance_contribution_bps(&s.admin, &200);
    let mut bands = Vec::new(&s.env);
    bands.push_back(band(-1_000, 20_000)); // risky: 2x
    bands.push_back(band(1, 5_000)); // good standing: 0.5x
    s.client.set_insurance_score_bands(&s.admin, &bands);
    assert_eq!(s.client.get_insurance_score_bands(), bands);

    // Fresh member: score 0 → risky band.
    assert_eq!(s.client.get_credit_score(&m0).score, 0);
    assert_eq!(s.client.get_member_insurance_rate(&m0), 400);

    // Contribution charges 100 + 4% = 104 and tops up the pool by 4.
    let tc = token::Client::new(&s.env, &s.token);
    let before = tc.balance(&m0);
    s.client.contribute(&m0, &s.token, &100);
    assert_eq!(before - tc.balance(&m0), 104);
    assert_eq!(s.client.get_insurance_pool(), 4);

    // On-time contribution raised the score → cheaper band.
    assert!(s.client.get_credit_score(&m0).score >= 1);
    assert_eq!(s.client.get_member_insurance_rate(&m0), 100);

    // Member below every band pays the base rate.
    let mut high = Vec::new(&s.env);
    high.push_back(band(1_000_000, 30_000));
    s.client.set_insurance_score_bands(&s.admin, &high);
    assert_eq!(s.client.get_member_insurance_rate(&m0), 200);

    // Empty list clears bands.
    s.client.set_insurance_score_bands(&s.admin, &Vec::new(&s.env));
    assert_eq!(s.client.get_insurance_score_bands().len(), 0);
}

#[test]
fn test_insurance_band_validation() {
    let s = setup();
    let err: soroban_sdk::Error = ExtError4::InvalidInsuranceBands.into();

    let mut unordered = Vec::new(&s.env);
    unordered.push_back(band(10, 10_000));
    unordered.push_back(band(10, 10_000));
    assert_eq!(s.client.try_set_insurance_score_bands(&s.admin, &unordered).unwrap_err().unwrap(), err);

    let mut zero = Vec::new(&s.env);
    zero.push_back(band(0, 0));
    assert_eq!(s.client.try_set_insurance_score_bands(&s.admin, &zero).unwrap_err().unwrap(), err);

    let mut huge = Vec::new(&s.env);
    huge.push_back(band(0, 100_001));
    assert_eq!(s.client.try_set_insurance_score_bands(&s.admin, &huge).unwrap_err().unwrap(), err);

    let mut many = Vec::new(&s.env);
    for i in 0..11 {
        many.push_back(band(i, 10_000));
    }
    assert_eq!(s.client.try_set_insurance_score_bands(&s.admin, &many).unwrap_err().unwrap(), err);

    assert_eq!(
        s.client.try_set_insurance_contribution_bps(&s.admin, &10_001).unwrap_err().unwrap(),
        ExtError4::InvalidInsuranceRate.into()
    );
}

#[test]
fn test_insurance_config_admin_only() {
    let s = setup();
    let outsider = Address::generate(&s.env);
    assert!(s.client.try_set_insurance_contribution_bps(&outsider, &100).is_err());
    assert!(s.client.try_set_insurance_score_bands(&outsider, &Vec::new(&s.env)).is_err());
}

// ── #1297: can_contribute ───────────────────────────────────────────────────

#[test]
fn test_can_contribute_ok_matches_contribute() {
    let s = setup();
    let m0 = s.members.get(0).unwrap();
    assert_eq!(s.client.can_contribute(&m0, &100, &s.token), ContributeCheck::Ok);
    s.client.contribute(&m0, &s.token, &100);
}

#[test]
fn test_can_contribute_already_contributed() {
    let s = setup();
    let m0 = s.members.get(0).unwrap();
    s.client.contribute(&m0, &s.token, &100);
    assert_eq!(s.client.can_contribute(&m0, &100, &s.token), ContributeCheck::AlreadyContributed);
    assert_eq!(
        s.client.try_contribute(&m0, &s.token, &100).unwrap_err().unwrap(),
        Error::AlreadyContributed.into()
    );
}

#[test]
fn test_can_contribute_invalid_amount_and_excess() {
    let s = setup();
    let m0 = s.members.get(0).unwrap();
    assert_eq!(s.client.can_contribute(&m0, &0, &s.token), ContributeCheck::InvalidAmount);
    assert_eq!(
        s.client.try_contribute(&m0, &s.token, &0).unwrap_err().unwrap(),
        Error::AmountMustBePositive.into()
    );
    assert_eq!(
        s.client.can_contribute(&m0, &101, &s.token),
        ContributeCheck::ExceedsRemainingContribution
    );
    assert_eq!(
        s.client.try_contribute(&m0, &s.token, &101).unwrap_err().unwrap(),
        Error::ExceedsRemainingContribution.into()
    );
}

#[test]
fn test_can_contribute_not_member_and_banned() {
    let s = setup();
    let outsider = Address::generate(&s.env);
    assert_eq!(s.client.can_contribute(&outsider, &100, &s.token), ContributeCheck::NotAMember);
    assert_eq!(
        s.client.try_contribute(&outsider, &s.token, &100).unwrap_err().unwrap(),
        Error::NotAMember.into()
    );
    s.client.ban_member(&0, &outsider, &hash(&s.env, 3));
    assert_eq!(s.client.can_contribute(&outsider, &100, &s.token), ContributeCheck::MemberBanned);
    assert!(s.client.try_contribute(&outsider, &s.token, &100).is_err());
}

#[test]
fn test_can_contribute_wrong_token() {
    let s = setup();
    let m0 = s.members.get(0).unwrap();
    let other = s.env.register_stellar_asset_contract_v2(s.admin.clone()).address();
    assert_eq!(s.client.can_contribute(&m0, &100, &other), ContributeCheck::TokenNotApproved);
    assert_eq!(
        s.client.try_contribute(&m0, &other, &100).unwrap_err().unwrap(),
        Error::TokenNotApproved.into()
    );
}

#[test]
fn test_can_contribute_exchange_rate_and_token_limit() {
    let s = setup();
    let m0 = s.members.get(0).unwrap();
    let other = s.env.register_stellar_asset_contract_v2(s.admin.clone()).address();
    s.client.add_approved_token(&other);
    assert_eq!(s.client.can_contribute(&m0, &100, &other), ContributeCheck::ExchangeRateNotSet);
    assert!(s.client.try_contribute(&m0, &other, &100).is_err());

    s.client.set_token_limit(&s.token, &50);
    assert_eq!(s.client.can_contribute(&m0, &100, &s.token), ContributeCheck::ExceedsTokenLimit);
    assert_eq!(
        s.client.try_contribute(&m0, &s.token, &100).unwrap_err().unwrap(),
        Error::ExceedsTokenLimit.into()
    );
}

#[test]
fn test_can_contribute_insufficient_balance_includes_insurance() {
    let s = setup();
    let m0 = s.members.get(0).unwrap();
    let tc = token::Client::new(&s.env, &s.token);
    let sink = Address::generate(&s.env);
    // Leave exactly 100: enough without insurance, not with a 1% deduction.
    tc.transfer(&m0, &sink, &(tc.balance(&m0) - 100));
    assert_eq!(s.client.can_contribute(&m0, &100, &s.token), ContributeCheck::Ok);
    s.client.set_insurance_contribution_bps(&s.admin, &100);
    assert_eq!(s.client.can_contribute(&m0, &100, &s.token), ContributeCheck::InsufficientBalance);
    assert!(s.client.try_contribute(&m0, &s.token, &100).is_err());
}

#[test]
fn test_can_contribute_window_closed() {
    let s = setup();
    let m0 = s.members.get(0).unwrap();
    s.env.ledger().with_mut(|l| l.timestamp += 3_601);
    assert_eq!(
        s.client.can_contribute(&m0, &100, &s.token),
        ContributeCheck::ContributionWindowClosed
    );
    assert_eq!(
        s.client.try_contribute(&m0, &s.token, &100).unwrap_err().unwrap(),
        Error::ContributionWindowClosed.into()
    );
}

#[test]
fn test_can_contribute_paused() {
    let s = setup();
    let m0 = s.members.get(0).unwrap();
    s.client.pause_group(&String::from_str(&s.env, "incident"));
    assert_eq!(s.client.can_contribute(&m0, &100, &s.token), ContributeCheck::ContractPaused);
    assert_eq!(
        s.client.try_contribute(&m0, &s.token, &100).unwrap_err().unwrap(),
        Error::ContractPaused.into()
    );
}

#[test]
fn test_can_contribute_frozen() {
    let s = setup();
    let m0 = s.members.get(0).unwrap();
    s.client.freeze_group(&s.admin, &0, &hash(&s.env, 4));
    assert_eq!(s.client.can_contribute(&m0, &100, &s.token), ContributeCheck::GroupFrozen);
    assert_eq!(
        s.client.try_contribute(&m0, &s.token, &100).unwrap_err().unwrap(),
        ExtError::GroupFrozen.into()
    );
}

#[test]
fn test_can_contribute_dissolved() {
    let s = setup();
    let m0 = s.members.get(0).unwrap();
    // Dissolution needs funds to distribute.
    s.client.contribute(&s.members.get(1).unwrap(), &s.token, &100);
    s.client.dissolve_group(&s.admin, &hash(&s.env, 5));
    assert_eq!(s.client.can_contribute(&m0, &100, &s.token), ContributeCheck::GroupDissolved);
    assert_eq!(
        s.client.try_contribute(&m0, &s.token, &100).unwrap_err().unwrap(),
        ExtError::GroupAlreadyDissolved.into()
    );
}

#[test]
fn test_can_contribute_charter_not_acknowledged() {
    let s = setup();
    let m0 = s.members.get(0).unwrap();
    s.client.set_group_charter(&s.admin, &hash(&s.env, 6), &String::from_str(&s.env, "ipfs://c"));
    assert_eq!(
        s.client.can_contribute(&m0, &100, &s.token),
        ContributeCheck::CharterNotAcknowledged
    );
    assert_eq!(
        s.client.try_contribute(&m0, &s.token, &100).unwrap_err().unwrap(),
        ExtError2::CharterNotAcknowledged.into()
    );
}

#[test]
fn test_can_contribute_member_exited() {
    let s = setup();
    let m0 = s.members.get(0).unwrap();
    s.client.request_emergency_exit(&m0);
    s.client.approve_exit(&m0);
    let res = s.client.can_contribute(&m0, &100, &s.token);
    assert!(res == ContributeCheck::MemberExited || res == ContributeCheck::NotAMember);
    assert!(s.client.try_contribute(&m0, &s.token, &100).is_err());
}

#[test]
fn test_can_contribute_group_not_yet_active() {
    let env = Env::default();
    env.mock_all_auths();
    let contract_id = env.register(AhjoorContract, ());
    let client = AhjoorContractClient::new(&env, &contract_id);
    let admin = Address::generate(&env);
    let token = env.register_stellar_asset_contract_v2(admin.clone()).address();
    let m = Address::generate(&env);
    let mut members = Vec::new(&env);
    members.push_back(m.clone());
    members.push_back(Address::generate(&env));
    let start = env.ledger().timestamp() + 1_000;
    client.init(
        &admin,
        &members,
        &100,
        &token,
        &3_600,
        &RoscaConfig {
            strategy: PayoutStrategy::RoundRobin,
            custom_order: None,
            penalty_amount: 0,
            exit_penalty_bps: 0,
            collective_goal: None,
            member_goals: None,
            fee_bps: 0,
            fee_recipient: None,
            max_defaults: 3,
            grace_period_ledgers: 0,
            use_timestamp_schedule: false,
            round_duration_seconds: 0,
            max_members: None,
            skip_fee: 0,
            max_skips_per_cycle: 0,
            voting_mode: VotingMode::Equal,
            late_fee_bps: 0,
            grace_period_seconds: 0,
            auction_enabled: false,
            auction_window_ledgers: 0,
            randomize_payout_order: false,
            reserve_enabled: false,
            reserve_contribution_bps: 0,
        },
        &Some(start),
    );
    assert_eq!(client.can_contribute(&m, &100, &token), ContributeCheck::GroupNotYetActive);
    assert_eq!(
        client.try_contribute(&m, &token, &100).unwrap_err().unwrap(),
        ExtError::GroupNotYetActive.into()
    );
}

#[test]
fn test_can_contribute_group_completed() {
    let s = setup();
    s.client.set_max_cycles(&s.admin, &Some(1));
    // One cycle = 3 rounds of 3 members.
    for _ in 0..3 {
        for m in s.members.iter() {
            s.client.contribute(&m, &s.token, &100);
        }
    }
    let m0 = s.members.get(0).unwrap();
    assert_eq!(s.client.can_contribute(&m0, &100, &s.token), ContributeCheck::GroupCompleted);
    assert_eq!(
        s.client.try_contribute(&m0, &s.token, &100).unwrap_err().unwrap(),
        ExtError3::GroupCompleted.into()
    );
}

#[test]
fn test_can_contribute_uninitialized_contract() {
    let env = Env::default();
    let contract_id = env.register(AhjoorContract, ());
    let client = AhjoorContractClient::new(&env, &contract_id);
    let a = Address::generate(&env);
    assert_eq!(client.can_contribute(&a, &100, &a), ContributeCheck::NotAMember);
}
