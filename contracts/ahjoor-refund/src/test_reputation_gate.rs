#![cfg(test)]
//! #1275: the reputation registry's combined score gates rule-based
//! auto-approval (threshold, reason-code rules, fast lane) once an admin sets
//! a minimum. Registry failures and missing scores fall back to existing rules.
use super::*;
use ahjoor_common::reputation::Reputation;
use ahjoor_payments::{AhjoorPaymentsContract, AhjoorPaymentsContractClient};
use soroban_sdk::token::{Client as TokenClient, StellarAssetClient as TokenAdminClient};
use soroban_sdk::{
    contract, contractimpl, contracttype, testutils::Address as _, Address, Env, String, Vec,
};

const PAYMENT_AMOUNT: i128 = 1_000;
const NOT_DELIVERED: u32 = 1;
const MIN_SCORE: u32 = 6_000;

#[contracttype]
enum MockKey {
    Score(Address),
    Fail,
}

/// Mock reputation registry: serves per-user combined scores and can be made
/// to fail `get_reputation` to exercise the fallback path.
#[contract]
pub struct MockReputationRegistry;

#[contractimpl]
impl MockReputationRegistry {
    pub fn set_score(env: Env, user: Address, score: u32) {
        env.storage().instance().set(&MockKey::Score(user), &score);
    }

    pub fn clear_score(env: Env, user: Address) {
        env.storage().instance().remove(&MockKey::Score(user));
    }

    pub fn set_fail(env: Env, fail: bool) {
        env.storage().instance().set(&MockKey::Fail, &fail);
    }

    pub fn report_signal(_env: Env, _source: Address, _user: Address, _raw: i128, _score: u32) {}

    pub fn get_reputation(env: Env, user: Address) -> Reputation {
        if env.storage().instance().get(&MockKey::Fail).unwrap_or(false) {
            panic!("registry unavailable");
        }
        let combined_score: Option<u32> = env.storage().instance().get(&MockKey::Score(user.clone()));
        Reputation {
            user,
            sources: Vec::new(&env),
            combined_score,
        }
    }
}

struct Setup<'a> {
    env: Env,
    refund_client: AhjoorRefundContractClient<'a>,
    payment_client: AhjoorPaymentsContractClient<'a>,
    registry: MockReputationRegistryClient<'a>,
    admin: Address,
    token: TokenClient<'a>,
    token_admin: TokenAdminClient<'a>,
    customer: Address,
    merchant: Address,
}

/// Registry configured with a minimum of `MIN_SCORE`, and the merchant's
/// threshold set to cover `PAYMENT_AMOUNT`.
fn setup<'a>() -> Setup<'a> {
    let env = Env::default();
    env.mock_all_auths();

    let payment_id = env.register(AhjoorPaymentsContract, ());
    let payment_client = AhjoorPaymentsContractClient::new(&env, &payment_id);

    let refund_id = env.register(AhjoorRefundContract, ());
    let refund_client = AhjoorRefundContractClient::new(&env, &refund_id);

    let registry_id = env.register(MockReputationRegistry, ());
    let registry = MockReputationRegistryClient::new(&env, &registry_id);

    let admin = Address::generate(&env);
    let token_addr = env.register_stellar_asset_contract_v2(admin.clone()).address();
    let token = TokenClient::new(&env, &token_addr);
    let token_admin = TokenAdminClient::new(&env, &token_addr);

    payment_client.initialize(&admin, &admin, &0u32);
    refund_client.initialize(&admin, &payment_id, &86_400u64, &None);
    refund_client.set_reputation_registry(&admin, &Some(registry_id));
    refund_client.set_min_reputation_score(&admin, &Some(MIN_SCORE));

    let customer = Address::generate(&env);
    let merchant = Address::generate(&env);
    refund_client.set_auto_approve_threshold(&merchant, &PAYMENT_AMOUNT);

    Setup {
        env,
        refund_client,
        payment_client,
        registry,
        admin,
        token,
        token_admin,
        customer,
        merchant,
    }
}

fn request(s: &Setup, reason_code: u32) -> u32 {
    s.token_admin.mint(&s.customer, &(PAYMENT_AMOUNT * 2));
    let pid = s.payment_client.create_payment(
        &s.customer,
        &s.merchant,
        &PAYMENT_AMOUNT,
        &s.token.address,
        &None,
        &None,
        &None,
    );
    s.payment_client.complete_payment(&pid);
    s.refund_client.request_refund(
        &s.customer,
        &pid,
        &PAYMENT_AMOUNT,
        &String::from_str(&s.env, "reason"),
        &reason_code,
    )
}

fn status(s: &Setup, refund_id: u32) -> RefundStatus {
    s.refund_client.get_refund(&refund_id).status
}

fn source(s: &Setup, refund_id: u32) -> Option<String> {
    s.refund_client.get_refund(&refund_id).auto_approved_source
}

// ===========================================================================
//  Configuration
// ===========================================================================

#[test]
fn test_set_and_get_min_reputation_score() {
    let s = setup();
    assert_eq!(s.refund_client.get_min_reputation_score(), Some(MIN_SCORE));

    s.refund_client.set_min_reputation_score(&s.admin, &None);
    assert_eq!(s.refund_client.get_min_reputation_score(), None);
}

#[test]
#[should_panic(expected = "Minimum reputation score exceeds maximum")]
fn test_min_reputation_score_above_max_rejected() {
    let s = setup();
    s.refund_client.set_min_reputation_score(&s.admin, &Some(10_001));
}

#[test]
#[should_panic]
fn test_set_min_reputation_score_requires_admin() {
    let s = setup();
    let stranger = Address::generate(&s.env);
    s.refund_client.set_min_reputation_score(&stranger, &Some(1_000));
}

// ===========================================================================
//  Threshold path
// ===========================================================================

#[test]
fn test_low_combined_score_blocks_threshold_auto_approval() {
    let s = setup();
    s.registry.set_score(&s.customer, &(MIN_SCORE - 1));

    let rid = request(&s, NOT_DELIVERED);
    assert_eq!(status(&s, rid), RefundStatus::Requested);
    assert_eq!(source(&s, rid), None);
}

#[test]
fn test_combined_score_at_minimum_keeps_threshold_auto_approval() {
    let s = setup();
    s.registry.set_score(&s.customer, &MIN_SCORE);

    let rid = request(&s, NOT_DELIVERED);
    assert_eq!(status(&s, rid), RefundStatus::Approved);
    assert_eq!(source(&s, rid), Some(String::from_str(&s.env, "threshold")));
}

#[test]
fn test_high_combined_score_keeps_threshold_auto_approval() {
    let s = setup();
    s.registry.set_score(&s.customer, &9_000);

    let rid = request(&s, NOT_DELIVERED);
    assert_eq!(status(&s, rid), RefundStatus::Approved);
    assert_eq!(source(&s, rid), Some(String::from_str(&s.env, "threshold")));
}

// ===========================================================================
//  Fallbacks to existing rules
// ===========================================================================

#[test]
fn test_customer_without_score_is_judged_by_existing_rules() {
    let s = setup();
    s.registry.clear_score(&s.customer);

    let rid = request(&s, NOT_DELIVERED);
    assert_eq!(status(&s, rid), RefundStatus::Approved);
}

#[test]
fn test_registry_failure_falls_back_to_existing_rules() {
    let s = setup();
    s.registry.set_score(&s.customer, &0);
    s.registry.set_fail(&true);

    let rid = request(&s, NOT_DELIVERED);
    assert_eq!(status(&s, rid), RefundStatus::Approved);
    assert_eq!(source(&s, rid), Some(String::from_str(&s.env, "threshold")));
}

#[test]
fn test_no_minimum_configured_ignores_registry_score() {
    let s = setup();
    s.refund_client.set_min_reputation_score(&s.admin, &None);
    s.registry.set_score(&s.customer, &0);

    let rid = request(&s, NOT_DELIVERED);
    assert_eq!(status(&s, rid), RefundStatus::Approved);
}

#[test]
fn test_no_registry_ignores_minimum() {
    let s = setup();
    s.refund_client.set_reputation_registry(&s.admin, &None);
    s.registry.set_score(&s.customer, &0);

    let rid = request(&s, NOT_DELIVERED);
    assert_eq!(status(&s, rid), RefundStatus::Approved);
}

// ===========================================================================
//  Reason-code rules
// ===========================================================================

#[test]
fn test_reason_rule_is_gated_by_combined_score() {
    let s = setup();
    s.refund_client
        .set_reason_auto_approve(&s.merchant, &NOT_DELIVERED, &PAYMENT_AMOUNT);
    s.registry.set_score(&s.customer, &(MIN_SCORE - 1));

    // The reason rule takes precedence over the threshold, so a failing score
    // sends the request to review instead of falling through to the threshold.
    let rid = request(&s, NOT_DELIVERED);
    assert_eq!(status(&s, rid), RefundStatus::Requested);
    assert_eq!(source(&s, rid), None);
}

#[test]
fn test_reason_rule_approves_with_sufficient_score() {
    let s = setup();
    s.refund_client
        .set_reason_auto_approve(&s.merchant, &NOT_DELIVERED, &PAYMENT_AMOUNT);
    s.registry.set_score(&s.customer, &MIN_SCORE);

    let rid = request(&s, NOT_DELIVERED);
    assert_eq!(status(&s, rid), RefundStatus::Approved);
    assert_eq!(source(&s, rid), Some(String::from_str(&s.env, "reason_rule")));
}

#[test]
fn test_reason_rule_falls_back_on_registry_failure() {
    let s = setup();
    s.refund_client
        .set_reason_auto_approve(&s.merchant, &NOT_DELIVERED, &PAYMENT_AMOUNT);
    s.registry.set_score(&s.customer, &0);
    s.registry.set_fail(&true);

    let rid = request(&s, NOT_DELIVERED);
    assert_eq!(status(&s, rid), RefundStatus::Approved);
    assert_eq!(source(&s, rid), Some(String::from_str(&s.env, "reason_rule")));
}

// ===========================================================================
//  Fast lane
// ===========================================================================

#[test]
fn test_fast_lane_is_gated_by_combined_score() {
    let s = setup();
    // No threshold for this merchant, so only the fast lane can approve.
    s.refund_client.set_auto_approve_threshold(&s.merchant, &0);
    s.refund_client.set_fast_lane_criteria(&s.admin, &1u32, &0u32);
    s.refund_client.opt_in_fast_lane(&s.merchant, &PAYMENT_AMOUNT);
    s.registry.set_score(&s.customer, &(MIN_SCORE - 1));

    let rid = request(&s, NOT_DELIVERED);
    assert_eq!(status(&s, rid), RefundStatus::Requested);

    s.registry.set_score(&s.customer, &MIN_SCORE);
    let rid = request(&s, NOT_DELIVERED);
    assert_eq!(status(&s, rid), RefundStatus::Approved);
    assert_eq!(source(&s, rid), Some(String::from_str(&s.env, "fast_lane")));
}

// ===========================================================================
//  Whitelist is not gated
// ===========================================================================

#[test]
fn test_whitelisted_merchant_ignores_combined_score() {
    let s = setup();
    s.refund_client.add_to_auto_approve(&s.admin, &s.merchant);
    s.registry.set_score(&s.customer, &0);

    let rid = request(&s, NOT_DELIVERED);
    assert_eq!(status(&s, rid), RefundStatus::Approved);
    assert_eq!(source(&s, rid), Some(String::from_str(&s.env, "whitelist")));
}
