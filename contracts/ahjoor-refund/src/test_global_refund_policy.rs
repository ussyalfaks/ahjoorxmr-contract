#![cfg(test)]
use super::*;
use soroban_sdk::token::Client as TokenClient;
use soroban_sdk::token::StellarAssetClient as TokenAdminClient;
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    Address, Env, String, Symbol, Vec,
};

use ahjoor_payments::{AhjoorPaymentsContract, AhjoorPaymentsContractClient};

// ---------------------------------------------------------------------------
// Shared setup
// ---------------------------------------------------------------------------

struct TestSetup<'a> {
    env: Env,
    refund_client: AhjoorRefundContractClient<'a>,
    payment_client: AhjoorPaymentsContractClient<'a>,
    admin: Address,
    token_addr: Address,
    token_client: TokenClient<'a>,
    token_admin_client: TokenAdminClient<'a>,
}

fn setup<'a>() -> TestSetup<'a> {
    let env = Env::default();
    env.mock_all_auths();

    let payment_id = env.register(AhjoorPaymentsContract, ());
    let payment_client = AhjoorPaymentsContractClient::new(&env, &payment_id);

    let refund_id = env.register(AhjoorRefundContract, ());
    let refund_client = AhjoorRefundContractClient::new(&env, &refund_id);

    let admin = Address::generate(&env);
    let token_addr = env
        .register_stellar_asset_contract_v2(admin.clone())
        .address();
    let token_client = TokenClient::new(&env, &token_addr);
    let token_admin_client = TokenAdminClient::new(&env, &token_addr);

    payment_client.initialize(&admin, &admin, &0u32);
    refund_client.initialize(&admin, &payment_id, &86_400u64, &None);

    TestSetup {
        env,
        refund_client,
        payment_client,
        admin,
        token_addr,
        token_client,
        token_admin_client,
    }
}

/// Create a completed payment and return its ID.
fn create_completed_payment<'a>(
    s: &TestSetup<'a>,
    customer: &Address,
    merchant: &Address,
    amount: i128,
) -> u32 {
    s.token_admin_client.mint(customer, &(amount * 2));
    let pid = s.payment_client.create_payment(
        customer,
        merchant,
        &amount,
        &s.token_addr,
        &None,
        &None,
        &None,
    );
    s.payment_client.complete_payment(&pid);
    pid
}

/// Request a refund and escrow the tokens.
fn request_refund<'a>(s: &TestSetup<'a>, customer: &Address, pid: u32, amount: i128) -> u32 {
    s.token_admin_client.mint(customer, &amount);
    s.refund_client.request_refund(
        customer,
        &pid,
        &amount,
        &String::from_str(&s.env, "defective product"),
        &0u32,
    )
}

// ===========================================================================
// set_global_refund_policy
// ===========================================================================

#[test]
fn test_set_global_refund_policy_stores_and_retrieves_correctly() {
    let s = setup();
    let excluded = Vec::new(&s.env);

    s.refund_client
        .set_global_refund_policy(&s.admin, &5_000u32, &8_000u32, &excluded);

    let (window, bps, tags) = s.refund_client.get_global_refund_policy();
    assert_eq!(window, 5_000);
    assert_eq!(bps, 8_000);
    assert_eq!(tags.len(), 0);
}

#[test]
fn test_set_global_refund_policy_with_excluded_tags() {
    let s = setup();
    let mut excluded = Vec::new(&s.env);
    excluded.push_back(Symbol::new(&s.env, "digital"));
    excluded.push_back(Symbol::new(&s.env, "food"));

    s.refund_client
        .set_global_refund_policy(&s.admin, &10_000u32, &5_000u32, &excluded);

    let (_, _, tags) = s.refund_client.get_global_refund_policy();
    assert_eq!(tags.len(), 2);
}

#[test]
fn test_set_global_refund_policy_overwrites_previous_policy() {
    let s = setup();
    let no_tags = Vec::new(&s.env);

    s.refund_client
        .set_global_refund_policy(&s.admin, &1_000u32, &10_000u32, &no_tags);
    // Overwrite with stricter settings
    s.refund_client
        .set_global_refund_policy(&s.admin, &500u32, &3_000u32, &no_tags);

    let (window, bps, _) = s.refund_client.get_global_refund_policy();
    assert_eq!(window, 500);
    assert_eq!(bps, 3_000);
}

#[test]
#[should_panic(expected = "MaxRefundBpsCannotExceed100Percent")]
fn test_set_global_refund_policy_rejects_bps_above_10000() {
    let s = setup();
    let no_tags = Vec::new(&s.env);
    s.refund_client
        .set_global_refund_policy(&s.admin, &1_000u32, &10_001u32, &no_tags);
}

#[test]
fn test_get_global_refund_policy_returns_permissive_defaults_when_unset() {
    let s = setup();
    let (window, bps, tags) = s.refund_client.get_global_refund_policy();
    assert_eq!(window, u32::MAX);
    assert_eq!(bps, 10_000);
    assert_eq!(tags.len(), 0);
}

// ===========================================================================
// validate_against_policy
// ===========================================================================

#[test]
fn test_validate_against_policy_passes_when_within_window_and_amount() {
    let s = setup();
    let merchant = Address::generate(&s.env);
    let no_tags = Vec::new(&s.env);

    // Publish a merchant policy: 100,000-ledger window, 100% refundable
    s.refund_client
        .publish_refund_policy(&merchant, &100_000u32, &10_000u32, &no_tags);

    let payment_created_at = s.env.ledger().timestamp();
    let valid = s.refund_client.validate_against_policy(
        &merchant,
        &payment_created_at,
        &500i128,
        &1_000i128,
        &no_tags,
    );
    assert!(valid);
}

#[test]
fn test_validate_against_policy_fails_outside_eligible_window() {
    let s = setup();
    let merchant = Address::generate(&s.env);
    let no_tags = Vec::new(&s.env);

    // Policy window: only 1 ledger (~5 s)
    s.refund_client
        .publish_refund_policy(&merchant, &1u32, &10_000u32, &no_tags);

    // Advance time well past the 1-ledger / 5-second window
    let payment_created_at = s.env.ledger().timestamp();
    s.env.ledger().with_mut(|l| {
        l.timestamp += 100; // 100 s elapsed → ~20 ledgers
    });

    let valid = s.refund_client.validate_against_policy(
        &merchant,
        &payment_created_at,
        &500i128,
        &1_000i128,
        &no_tags,
    );
    assert!(!valid);
}

#[test]
fn test_validate_against_policy_fails_when_amount_exceeds_max_bps() {
    let s = setup();
    let merchant = Address::generate(&s.env);
    let no_tags = Vec::new(&s.env);

    // Policy: max 50% refund (5_000 bps) with a wide window
    s.refund_client
        .publish_refund_policy(&merchant, &u32::MAX, &5_000u32, &no_tags);

    let payment_created_at = s.env.ledger().timestamp();
    // Requesting 600 on a 1_000 payment = 60%, above the 50% cap
    let valid = s.refund_client.validate_against_policy(
        &merchant,
        &payment_created_at,
        &600i128,
        &1_000i128,
        &no_tags,
    );
    assert!(!valid);
}

#[test]
fn test_validate_against_policy_fails_when_tag_is_excluded() {
    let s = setup();
    let merchant = Address::generate(&s.env);

    let mut excluded = Vec::new(&s.env);
    excluded.push_back(Symbol::new(&s.env, "digital"));

    s.refund_client
        .publish_refund_policy(&merchant, &u32::MAX, &10_000u32, &excluded);

    let mut payment_tags = Vec::new(&s.env);
    payment_tags.push_back(Symbol::new(&s.env, "digital"));

    let payment_created_at = s.env.ledger().timestamp();
    let valid = s.refund_client.validate_against_policy(
        &merchant,
        &payment_created_at,
        &500i128,
        &1_000i128,
        &payment_tags,
    );
    assert!(!valid);
}

#[test]
fn test_validate_against_policy_passes_with_no_policy_set() {
    // No policy set → no restrictions → should return true
    let s = setup();
    let merchant = Address::generate(&s.env);
    let no_tags = Vec::new(&s.env);
    let payment_created_at = s.env.ledger().timestamp();

    let valid = s.refund_client.validate_against_policy(
        &merchant,
        &payment_created_at,
        &999i128,
        &1_000i128,
        &no_tags,
    );
    assert!(valid);
}

// ===========================================================================
// update_refund_fee / get_refund_fee
// ===========================================================================

#[test]
fn test_get_refund_fee_returns_zero_before_any_configuration() {
    let s = setup();
    assert_eq!(s.refund_client.get_refund_fee(), 0);
}

#[test]
fn test_update_refund_fee_stores_new_value() {
    let s = setup();
    s.refund_client.update_refund_fee(&s.admin, &100u32); // 1%
    assert_eq!(s.refund_client.get_refund_fee(), 100);
}

#[test]
fn test_update_refund_fee_to_zero_clears_fee() {
    let s = setup();
    s.refund_client.update_refund_fee(&s.admin, &50u32);
    s.refund_client.update_refund_fee(&s.admin, &0u32);
    assert_eq!(s.refund_client.get_refund_fee(), 0);
}

#[test]
#[should_panic(expected = "Refund fee cannot exceed 200 basis points (2%)")]
fn test_update_refund_fee_above_200_bps_panics() {
    let s = setup();
    s.refund_client.update_refund_fee(&s.admin, &201u32);
}

#[test]
fn test_update_refund_fee_exactly_200_bps_is_accepted() {
    let s = setup();
    s.refund_client.update_refund_fee(&s.admin, &200u32);
    assert_eq!(s.refund_client.get_refund_fee(), 200);
}

#[test]
fn test_fee_is_deducted_from_customer_payout_on_process() {
    // Set up: 100 bps (1%) fee, with a fee recipient
    let env = Env::default();
    env.mock_all_auths();

    let payment_id = env.register(AhjoorPaymentsContract, ());
    let payment_client = AhjoorPaymentsContractClient::new(&env, &payment_id);

    let refund_id = env.register(AhjoorRefundContract, ());
    let refund_client = AhjoorRefundContractClient::new(&env, &refund_id);

    let admin = Address::generate(&env);
    let fee_recipient = Address::generate(&env);
    let token_addr = env
        .register_stellar_asset_contract_v2(admin.clone())
        .address();
    let token_client = TokenClient::new(&env, &token_addr);
    let token_admin_client = TokenAdminClient::new(&env, &token_addr);

    payment_client.initialize(&admin, &admin, &0u32);

    let config = RefundInitConfig {
        escrow_contract: None,
        refund_fee_bps: 100, // 1%
        fee_recipient: Some(fee_recipient.clone()),
        auto_reject_window_seconds: 0,
        appeal_window_seconds: 0,
        refund_tiers: None,
        refund_cooldown_seconds: 0,
        customer_cancel_window_seconds: 0,
    };
    refund_client.initialize(&admin, &payment_id, &86_400u64, &Some(config));

    let customer = Address::generate(&env);
    let merchant = Address::generate(&env);

    token_admin_client.mint(&customer, &2_000);
    let pid = payment_client.create_payment(
        &customer,
        &merchant,
        &1_000,
        &token_addr,
        &None,
        &None,
        &None,
    );
    payment_client.complete_payment(&pid);

    // Escrow the refund amount
    token_admin_client.mint(&customer, &1_000);
    let rid = refund_client.request_refund(
        &customer,
        &pid,
        &1_000,
        &String::from_str(&env, "broken"),
        &0u32,
    );

    // Fund the refund contract so it can pay out
    token_admin_client.mint(&refund_id, &1_000);

    refund_client.approve_refund(&admin, &rid);

    let customer_before = token_client.balance(&customer);
    let fee_recipient_before = token_client.balance(&fee_recipient);

    refund_client.process_refund(&admin, &rid);

    // 1% of 1_000 = 10 goes to fee_recipient; customer gets 990
    assert_eq!(token_client.balance(&customer), customer_before + 990);
    assert_eq!(
        token_client.balance(&fee_recipient),
        fee_recipient_before + 10
    );

    // fee_amount field on the refund is recorded
    let refund = refund_client.get_refund(&rid);
    assert_eq!(refund.fee_amount, Some(10));
}

#[test]
fn test_no_fee_deducted_when_fee_bps_is_zero() {
    let s = setup();
    let customer = Address::generate(&s.env);
    let merchant = Address::generate(&s.env);

    // fee is 0 by default after setup()
    let pid = create_completed_payment(&s, &customer, &merchant, 1_000);
    let rid = request_refund(&s, &customer, pid, 1_000);

    // Fund refund contract
    s.token_admin_client.mint(&s.refund_client.address, &1_000);

    s.refund_client.approve_refund(&s.admin, &rid);

    let customer_before = s.token_client.balance(&customer);
    s.refund_client.process_refund(&s.admin, &rid);

    assert_eq!(s.token_client.balance(&customer), customer_before + 1_000);
    assert_eq!(s.refund_client.get_refund(&rid).fee_amount, None);
}

// ===========================================================================
// batch_reject_refunds
// ===========================================================================

#[test]
fn test_batch_reject_all_valid_requested_refunds() {
    let s = setup();
    let customer = Address::generate(&s.env);
    let merchant = Address::generate(&s.env);

    let pid1 = create_completed_payment(&s, &customer, &merchant, 500);
    let pid2 = create_completed_payment(&s, &customer, &merchant, 500);
    let rid0 = request_refund(&s, &customer, pid1, 100);
    let rid1 = request_refund(&s, &customer, pid2, 100);

    let mut ids = Vec::new(&s.env);
    ids.push_back(rid0);
    ids.push_back(rid1);
    let reason_hash = soroban_sdk::BytesN::from_array(&s.env, &[1u8; 32]);

    let result = s.refund_client.batch_reject_refunds(&s.admin, &ids, &reason_hash);

    assert_eq!(result.processed.len(), 2);
    assert_eq!(result.skipped.len(), 0);

    assert_eq!(
        s.refund_client.get_refund(&rid0).status,
        RefundStatus::Rejected
    );
    assert_eq!(
        s.refund_client.get_refund(&rid1).status,
        RefundStatus::Rejected
    );
}

#[test]
fn test_batch_reject_skips_non_requested_ids() {
    let s = setup();
    let customer = Address::generate(&s.env);
    let merchant = Address::generate(&s.env);

    let pid = create_completed_payment(&s, &customer, &merchant, 500);
    let rid_requested = request_refund(&s, &customer, pid, 100);

    // Approve a second refund so it is not in Requested state
    let pid2 = create_completed_payment(&s, &customer, &merchant, 500);
    let rid_approved = request_refund(&s, &customer, pid2, 100);
    s.refund_client.approve_refund(&s.admin, &rid_approved);

    // Also include a completely non-existent ID
    let rid_nonexistent = 9999u32;

    let mut ids = Vec::new(&s.env);
    ids.push_back(rid_requested);
    ids.push_back(rid_approved);
    ids.push_back(rid_nonexistent);
    let reason_hash = soroban_sdk::BytesN::from_array(&s.env, &[2u8; 32]);

    let result = s.refund_client.batch_reject_refunds(&s.admin, &ids, &reason_hash);

    // Only the Requested refund is processed; the other two are skipped
    assert_eq!(result.processed.len(), 1);
    assert_eq!(result.skipped.len(), 2);

    assert_eq!(
        s.refund_client.get_refund(&rid_requested).status,
        RefundStatus::Rejected
    );
    assert_eq!(
        s.refund_client.get_refund(&rid_approved).status,
        RefundStatus::Approved
    );
}

#[test]
fn test_batch_reject_empty_input_returns_empty_result() {
    let s = setup();
    let empty: Vec<u32> = Vec::new(&s.env);
    let reason_hash = soroban_sdk::BytesN::from_array(&s.env, &[0u8; 32]);

    let result = s.refund_client.batch_reject_refunds(&s.admin, &empty, &reason_hash);

    assert_eq!(result.processed.len(), 0);
    assert_eq!(result.skipped.len(), 0);
}

#[test]
#[should_panic(expected = "Batch size exceeds maximum allowed")]
fn test_batch_reject_exceeds_max_batch_size_panics() {
    let s = setup();
    let customer = Address::generate(&s.env);
    let merchant = Address::generate(&s.env);

    // Default max batch is 20; create 21 IDs
    let mut ids = Vec::new(&s.env);
    for _ in 0..21 {
        let pid = create_completed_payment(&s, &customer, &merchant, 100);
        let rid = request_refund(&s, &customer, pid, 50);
        ids.push_back(rid);
    }
    let reason_hash = soroban_sdk::BytesN::from_array(&s.env, &[3u8; 32]);
    s.refund_client
        .batch_reject_refunds(&s.admin, &ids, &reason_hash);
}

#[test]
fn test_batch_reject_mixed_sets_rejected_at_on_processed_ids() {
    let s = setup();
    let customer = Address::generate(&s.env);
    let merchant = Address::generate(&s.env);

    let pid = create_completed_payment(&s, &customer, &merchant, 500);
    let rid = request_refund(&s, &customer, pid, 100);

    let mut ids = Vec::new(&s.env);
    ids.push_back(rid);
    ids.push_back(8888u32); // non-existent → skipped
    let reason_hash = soroban_sdk::BytesN::from_array(&s.env, &[4u8; 32]);

    let result = s.refund_client.batch_reject_refunds(&s.admin, &ids, &reason_hash);

    assert_eq!(result.processed.len(), 1);
    assert_eq!(result.skipped.len(), 1);

    let refund = s.refund_client.get_refund(&rid);
    assert!(refund.rejected_at.is_some());
}

// ===========================================================================
// settle_expired_counter_offer
// ===========================================================================

/// Build a scenario with a live counter-offer on refund 0.
/// Returns (env, refund_client, customer, refund_id).
fn setup_with_active_counter_offer<'a>() -> (
    Env,
    AhjoorRefundContractClient<'a>,
    Address, // admin
    Address, // customer
    Address, // merchant
    Address, // token
    TokenClient<'a>,
    TokenAdminClient<'a>,
) {
    let env = Env::default();
    env.mock_all_auths();

    let payment_id = env.register(AhjoorPaymentsContract, ());
    let payment_client = AhjoorPaymentsContractClient::new(&env, &payment_id);

    let refund_id_addr = env.register(AhjoorRefundContract, ());
    let refund_client = AhjoorRefundContractClient::new(&env, &refund_id_addr);

    let admin = Address::generate(&env);
    let customer = Address::generate(&env);
    let merchant = Address::generate(&env);
    let token_addr = env
        .register_stellar_asset_contract_v2(admin.clone())
        .address();
    let token_client = TokenClient::new(&env, &token_addr);
    let token_admin_client = TokenAdminClient::new(&env, &token_addr);

    payment_client.initialize(&admin, &admin, &0u32);
    payment_client.set_min_collateral(&0i128);
    payment_client.approve_merchant(&merchant);
    refund_client.initialize(&admin, &payment_id, &86_400u64, &None);

    // Set a short counter-offer expiry (1 hour)
    let expiry_seconds = 3_600u64;
    refund_client.set_counter_offer_expiry_seconds(&admin, &expiry_seconds);

    // Create a completed payment
    token_admin_client.mint(&customer, &2_000);
    let pid = payment_client.create_payment(
        &customer,
        &merchant,
        &1_000,
        &token_addr,
        &None,
        &None,
        &None,
    );
    payment_client.complete_payment(&pid);

    // Fund the refund contract to cover payouts
    token_admin_client.mint(&refund_id_addr, &2_000);

    // Customer requests a refund
    token_admin_client.mint(&customer, &1_000);
    refund_client.request_refund(
        &customer,
        &pid,
        &1_000,
        &String::from_str(&env, "defective"),
        &0u32,
    );

    // Merchant counter-offers at 600
    refund_client.counter_offer_refund(&merchant, &0u32, &600);

    (
        env,
        refund_client,
        admin,
        customer,
        merchant,
        token_addr,
        token_client,
        token_admin_client,
    )
}

#[test]
fn test_settle_expired_counter_offer_accept_on_expiry_pays_original_amount() {
    let (env, refund_client, admin, customer, _merchant, _token, token_client, _) =
        setup_with_active_counter_offer();

    // Default resolution is accept (pay original amount)
    refund_client.set_counter_offer_resolution(&admin, &true);

    let bal_before = token_client.balance(&customer);

    // Advance past the 1-hour expiry
    env.ledger().with_mut(|l| {
        l.timestamp += 3_601;
    });

    refund_client.settle_expired_counter_offer(&0u32);

    let refund = refund_client.get_refund(&0u32);
    assert_eq!(refund.status, RefundStatus::Processed);
    // Customer receives the original 1_000, not the counter-offer 600
    assert_eq!(token_client.balance(&customer), bal_before + 1_000);
}

#[test]
fn test_settle_expired_counter_offer_reject_on_expiry_sets_rejected_status() {
    let (env, refund_client, admin, customer, _merchant, _token, token_client, _) =
        setup_with_active_counter_offer();

    // Configure: reject the refund on expiry
    refund_client.set_counter_offer_resolution(&admin, &false);

    let bal_before = token_client.balance(&customer);

    env.ledger().with_mut(|l| {
        l.timestamp += 3_601;
    });

    refund_client.settle_expired_counter_offer(&0u32);

    let refund = refund_client.get_refund(&0u32);
    assert_eq!(refund.status, RefundStatus::Rejected);
    // Escrowed tokens returned to customer regardless of reject path
    assert_eq!(token_client.balance(&customer), bal_before + 1_000);
}

#[test]
#[should_panic(expected = "Counter-offer has not expired yet")]
fn test_settle_expired_counter_offer_panics_before_expiry() {
    let (_env, refund_client, _admin, _customer, _merchant, _token, _token_client, _) =
        setup_with_active_counter_offer();

    // Do not advance the clock — expiry has not passed
    refund_client.settle_expired_counter_offer(&0u32);
}

#[test]
#[should_panic(expected = "Refund is not in CounterOffered state")]
fn test_settle_expired_counter_offer_panics_on_non_counter_offered_refund() {
    let s = setup();
    let customer = Address::generate(&s.env);
    let merchant = Address::generate(&s.env);

    let pid = create_completed_payment(&s, &customer, &merchant, 500);
    let rid = request_refund(&s, &customer, pid, 100);

    // Refund is in Requested state, not CounterOffered
    s.refund_client.settle_expired_counter_offer(&rid);
}
