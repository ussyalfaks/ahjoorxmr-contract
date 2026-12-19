#![cfg(test)]
//! #1292: joining is gated on the reputation registry's combined score.
use super::*;
use crate::errors::ExtError5;
use ahjoor_common::reputation::Reputation;
use soroban_sdk::{
    contract, contractimpl, contracttype,
    testutils::{Address as _, Events},
    token, Address, Env, IntoVal, Symbol, Val, Vec,
};

// ── Mock registry ────────────────────────────────────────────────────────────

#[contracttype]
#[derive(Clone)]
enum MockRegistryKey {
    Score(Address),
    Broken,
}

/// Registry stand-in: returns a preset combined score per user, or fails
/// every read while `broken`.
#[contract]
pub struct MockGateRegistry;

#[contractimpl]
impl MockGateRegistry {
    pub fn set_score(env: Env, user: Address, score: Option<u32>) {
        let key = MockRegistryKey::Score(user);
        match score {
            Some(v) => env.storage().instance().set(&key, &v),
            None => env.storage().instance().remove(&key),
        }
    }

    pub fn set_broken(env: Env, broken: bool) {
        env.storage()
            .instance()
            .set(&MockRegistryKey::Broken, &broken);
    }

    pub fn get_reputation(env: Env, user: Address) -> Reputation {
        if env
            .storage()
            .instance()
            .get(&MockRegistryKey::Broken)
            .unwrap_or(false)
        {
            panic!("registry down");
        }
        Reputation {
            user: user.clone(),
            sources: Vec::new(&env),
            combined_score: env.storage().instance().get(&MockRegistryKey::Score(user)),
        }
    }

    /// Accepts the credit-score reports the group sends.
    pub fn report_signal(_env: Env, _source: Address, _user: Address, _raw: i128, _score: u32) {}
}

// ── Setup ────────────────────────────────────────────────────────────────────

struct Setup<'a> {
    env: Env,
    client: AhjoorContractClient<'a>,
    registry: MockGateRegistryClient<'a>,
    admin: Address,
}

/// A two-member group with room for ten, wired to the mock registry but
/// with no minimum combined score set.
fn setup<'a>() -> Setup<'a> {
    let env = Env::default();
    env.mock_all_auths();

    let contract_id = env.register(AhjoorContract, ());
    let client = AhjoorContractClient::new(&env, &contract_id);

    let admin = Address::generate(&env);
    let token = env
        .register_stellar_asset_contract_v2(admin.clone())
        .address();
    let token_admin = token::StellarAssetClient::new(&env, &token);

    let mut members = Vec::new(&env);
    members.push_back(admin.clone());
    members.push_back(Address::generate(&env));
    for m in members.iter() {
        token_admin.mint(&m, &10_000);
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
            max_members: Some(10),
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

    let registry_id = env.register(MockGateRegistry, ());
    let registry = MockGateRegistryClient::new(&env, &registry_id);
    client.set_reputation_registry(&admin, &Some(registry_id));

    Setup {
        env,
        client,
        registry,
        admin,
    }
}

/// A non-member whose combined registry score is `score`.
fn outsider(s: &Setup, score: Option<u32>) -> Address {
    let user = Address::generate(&s.env);
    s.registry.set_score(&user, &score);
    user
}

fn is_member(s: &Setup, who: &Address) -> bool {
    s.client.get_group_info().members.contains(who)
}

// ── Configuration ────────────────────────────────────────────────────────────

#[test]
fn gate_is_off_by_default() {
    let s = setup();
    assert_eq!(s.client.get_min_combined_score(), 0);
    assert_eq!(
        s.client.get_registry_failure_mode(),
        RegistryFailureMode::Deny
    );
    let low = outsider(&s, Some(0));
    s.client.add_member(&low);
    assert!(is_member(&s, &low));
}

#[test]
fn admin_sets_min_combined_score() {
    let s = setup();
    s.client.set_min_combined_score(&s.admin, &6_000);
    let expected: Vec<Val> = (Symbol::new(&s.env, "min_combined_score_set"),).into_val(&s.env);
    assert!(s.env.events().all().iter().any(|e| e.1 == expected));
    assert_eq!(s.client.get_min_combined_score(), 6_000);
}

#[test]
fn min_combined_score_above_max_is_rejected() {
    let s = setup();
    let res = s.client.try_set_min_combined_score(&s.admin, &10_001);
    assert_eq!(res, Err(Ok(ExtError5::InvalidMinCombinedScore.into())));
    // The upper bound itself is accepted.
    s.client.set_min_combined_score(&s.admin, &10_000);
}

#[test]
fn gate_settings_require_admin() {
    let s = setup();
    let other = Address::generate(&s.env);
    assert!(s.client.try_set_min_combined_score(&other, &6_000).is_err());
    assert!(s
        .client
        .try_set_registry_failure_mode(&other, &RegistryFailureMode::Allow)
        .is_err());
}

#[test]
fn admin_sets_registry_failure_mode() {
    let s = setup();
    s.client
        .set_registry_failure_mode(&s.admin, &RegistryFailureMode::Allow);
    assert_eq!(
        s.client.get_registry_failure_mode(),
        RegistryFailureMode::Allow
    );
}

// ── Enforcement ──────────────────────────────────────────────────────────────

#[test]
fn join_below_min_combined_score_is_rejected() {
    let s = setup();
    s.client.set_min_combined_score(&s.admin, &6_000);
    let low = outsider(&s, Some(5_999));
    let res = s.client.try_add_member(&low);
    assert_eq!(res, Err(Ok(ExtError5::CombinedScoreTooLow.into())));
    assert!(!is_member(&s, &low));
}

#[test]
fn join_at_or_above_min_combined_score_succeeds() {
    let s = setup();
    s.client.set_min_combined_score(&s.admin, &6_000);
    let exact = outsider(&s, Some(6_000));
    let high = outsider(&s, Some(9_000));
    s.client.add_member(&exact);
    s.client.add_member(&high);
    assert!(is_member(&s, &exact));
    assert!(is_member(&s, &high));
}

#[test]
fn user_without_history_counts_as_neutral() {
    let s = setup();
    let unknown = outsider(&s, None);
    s.client.set_min_combined_score(&s.admin, &5_001);
    assert_eq!(
        s.client.try_add_member(&unknown),
        Err(Ok(ExtError5::CombinedScoreTooLow.into()))
    );
    s.client.set_min_combined_score(&s.admin, &5_000);
    s.client.add_member(&unknown);
    assert!(is_member(&s, &unknown));
}

#[test]
fn gate_is_skipped_without_a_registry() {
    let s = setup();
    s.client.set_min_combined_score(&s.admin, &9_000);
    s.client.set_reputation_registry(&s.admin, &None);
    let low = outsider(&s, Some(0));
    s.client.add_member(&low);
    assert!(is_member(&s, &low));
}

#[test]
fn join_request_is_gated() {
    let s = setup();
    s.client.set_group_private(&true);
    s.client.set_min_combined_score(&s.admin, &6_000);
    let low = outsider(&s, Some(1_000));
    let res = s.client.try_request_to_join(&low);
    assert_eq!(res, Err(Ok(ExtError5::CombinedScoreTooLow.into())));
    assert!(!s.client.has_pending_join_request(&low));

    let good = outsider(&s, Some(7_000));
    s.client.request_to_join(&good);
    s.client.approve_join_request(&good);
    assert!(is_member(&s, &good));
}

#[test]
fn approval_rechecks_score_at_join_time() {
    let s = setup();
    s.client.set_group_private(&true);
    s.client.set_min_combined_score(&s.admin, &6_000);
    let user = outsider(&s, Some(7_000));
    s.client.request_to_join(&user);
    // The user's record elsewhere worsens before the admin approves.
    s.registry.set_score(&user, &Some(2_000));
    let res = s.client.try_approve_join_request(&user);
    assert_eq!(res, Err(Ok(ExtError5::CombinedScoreTooLow.into())));
    assert!(!is_member(&s, &user));
}

#[test]
fn waitlist_is_gated() {
    let s = setup();
    s.client.set_min_combined_score(&s.admin, &6_000);
    let low = outsider(&s, Some(100));
    let res = s.client.try_join_waitlist(&low);
    assert_eq!(res, Err(Ok(ExtError5::CombinedScoreTooLow.into())));

    let good = outsider(&s, Some(8_000));
    s.client.join_waitlist(&good);
    assert_eq!(s.client.get_waitlist().len(), 1);
}

#[test]
fn other_join_checks_still_apply_first() {
    let s = setup();
    s.client.set_min_combined_score(&s.admin, &6_000);
    // Not private: the request fails on that, not on the score.
    let low = outsider(&s, Some(0));
    assert!(s.client.try_request_to_join(&low).is_err());
    assert_ne!(
        s.client.try_request_to_join(&low),
        Err(Ok(ExtError5::CombinedScoreTooLow.into()))
    );
}

// ── Registry failure ─────────────────────────────────────────────────────────

#[test]
fn registry_failure_denies_by_default() {
    let s = setup();
    s.client.set_min_combined_score(&s.admin, &6_000);
    let user = outsider(&s, Some(9_000));
    s.registry.set_broken(&true);
    let res = s.client.try_add_member(&user);
    assert_eq!(
        res,
        Err(Ok(ExtError5::ReputationRegistryUnavailable.into()))
    );
    assert!(!is_member(&s, &user));
}

#[test]
fn registry_failure_allows_when_configured() {
    let s = setup();
    s.client.set_min_combined_score(&s.admin, &6_000);
    s.client
        .set_registry_failure_mode(&s.admin, &RegistryFailureMode::Allow);
    let user = outsider(&s, Some(0));
    s.registry.set_broken(&true);
    s.client.add_member(&user);
    assert!(is_member(&s, &user));
}

#[test]
fn registry_that_is_not_a_contract_counts_as_failure() {
    let s = setup();
    s.client.set_min_combined_score(&s.admin, &6_000);
    s.client
        .set_reputation_registry(&s.admin, &Some(Address::generate(&s.env)));
    let user = Address::generate(&s.env);
    assert_eq!(
        s.client.try_add_member(&user),
        Err(Ok(ExtError5::ReputationRegistryUnavailable.into()))
    );

    s.client
        .set_registry_failure_mode(&s.admin, &RegistryFailureMode::Allow);
    s.client.add_member(&user);
    assert!(is_member(&s, &user));
}

#[test]
fn allow_mode_still_enforces_a_readable_low_score() {
    let s = setup();
    s.client.set_min_combined_score(&s.admin, &6_000);
    s.client
        .set_registry_failure_mode(&s.admin, &RegistryFailureMode::Allow);
    let low = outsider(&s, Some(1_000));
    assert_eq!(
        s.client.try_add_member(&low),
        Err(Ok(ExtError5::CombinedScoreTooLow.into()))
    );
}
