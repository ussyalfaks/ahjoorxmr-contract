#![cfg(test)]
//! #1277: merchant-configured evidence requirements per reason code.
//! Covers `set_required_evidence`, `get_required_evidence`,
//! `submit_customer_evidence`, `get_customer_evidence`, and the approval gates.
use super::*;
use ahjoor_payments::{AhjoorPaymentsContract, AhjoorPaymentsContractClient};
use soroban_sdk::token::{Client as TokenClient, StellarAssetClient as TokenAdminClient};
use soroban_sdk::{testutils::Address as _, Address, BytesN, Env, String, Vec};

const PAYMENT_AMOUNT: i128 = 1_000;

const DEFECTIVE: u32 = 0;
const NOT_DELIVERED: u32 = 1;

struct Setup<'a> {
    env: Env,
    refund_client: AhjoorRefundContractClient<'a>,
    payment_client: AhjoorPaymentsContractClient<'a>,
    admin: Address,
    token: TokenClient<'a>,
    token_admin: TokenAdminClient<'a>,
    customer: Address,
    merchant: Address,
}

fn setup<'a>() -> Setup<'a> {
    let env = Env::default();
    env.mock_all_auths();

    let payment_id = env.register(AhjoorPaymentsContract, ());
    let payment_client = AhjoorPaymentsContractClient::new(&env, &payment_id);

    let refund_id = env.register(AhjoorRefundContract, ());
    let refund_client = AhjoorRefundContractClient::new(&env, &refund_id);

    let admin = Address::generate(&env);
    let token_addr = env.register_stellar_asset_contract_v2(admin.clone()).address();
    let token = TokenClient::new(&env, &token_addr);
    let token_admin = TokenAdminClient::new(&env, &token_addr);

    payment_client.initialize(&admin, &admin, &0u32);
    refund_client.initialize(&admin, &payment_id, &86_400u64, &None);

    let customer = Address::generate(&env);
    let merchant = Address::generate(&env);

    Setup {
        env,
        refund_client,
        payment_client,
        admin,
        token,
        token_admin,
        customer,
        merchant,
    }
}

fn make_payment(s: &Setup) -> u32 {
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
    pid
}

fn request(s: &Setup, reason_code: u32) -> u32 {
    let pid = make_payment(s);
    s.refund_client.request_refund(
        &s.customer,
        &pid,
        &PAYMENT_AMOUNT,
        &String::from_str(&s.env, "damaged"),
        &reason_code,
    )
}

fn status(s: &Setup, refund_id: u32) -> RefundStatus {
    s.refund_client.get_refund(&refund_id).status
}

fn hashes(s: &Setup, n: u32) -> Vec<BytesN<32>> {
    let mut v = Vec::new(&s.env);
    for i in 0..n {
        v.push_back(BytesN::from_array(&s.env, &[i as u8 + 1; 32]));
    }
    v
}

// ===========================================================================
//  set / get
// ===========================================================================

#[test]
fn test_set_and_get_required_evidence() {
    let s = setup();
    assert!(s.refund_client.get_required_evidence(&s.merchant).is_empty());

    s.refund_client.set_required_evidence(&s.merchant, &DEFECTIVE, &2);
    s.refund_client.set_required_evidence(&s.merchant, &NOT_DELIVERED, &1);

    let reqs = s.refund_client.get_required_evidence(&s.merchant);
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs.get(DEFECTIVE), Some(2));
    assert_eq!(reqs.get(NOT_DELIVERED), Some(1));

    // Requirements are per merchant.
    let other = Address::generate(&s.env);
    assert!(s.refund_client.get_required_evidence(&other).is_empty());
}

#[test]
fn test_set_required_evidence_overwrites_and_zero_removes() {
    let s = setup();
    s.refund_client.set_required_evidence(&s.merchant, &DEFECTIVE, &3);
    s.refund_client.set_required_evidence(&s.merchant, &DEFECTIVE, &1);
    assert_eq!(
        s.refund_client.get_required_evidence(&s.merchant).get(DEFECTIVE),
        Some(1)
    );

    s.refund_client.set_required_evidence(&s.merchant, &DEFECTIVE, &0);
    assert!(s.refund_client.get_required_evidence(&s.merchant).is_empty());
}

#[test]
#[should_panic(expected = "Invalid reason code")]
fn test_set_required_evidence_rejects_invalid_reason_code() {
    let s = setup();
    s.refund_client.set_required_evidence(&s.merchant, &5u32, &1);
}

#[test]
#[should_panic(expected = "exceeds maximum")]
fn test_set_required_evidence_rejects_count_over_max() {
    let s = setup();
    s.refund_client.set_required_evidence(&s.merchant, &DEFECTIVE, &11);
}

// ===========================================================================
//  customer evidence
// ===========================================================================

#[test]
fn test_submit_customer_evidence_stores_hashes() {
    let s = setup();
    let rid = request(&s, DEFECTIVE);
    assert!(s.refund_client.get_customer_evidence(&rid).is_empty());

    s.refund_client
        .submit_customer_evidence(&s.customer, &rid, &hashes(&s, 2));
    assert_eq!(s.refund_client.get_customer_evidence(&rid), hashes(&s, 2));

    // A second submission replaces the first.
    s.refund_client
        .submit_customer_evidence(&s.customer, &rid, &hashes(&s, 1));
    assert_eq!(s.refund_client.get_customer_evidence(&rid), hashes(&s, 1));
}

#[test]
#[should_panic(expected = "Only the refund customer can submit evidence")]
fn test_submit_customer_evidence_rejects_other_address() {
    let s = setup();
    let rid = request(&s, DEFECTIVE);
    let stranger = Address::generate(&s.env);
    s.refund_client
        .submit_customer_evidence(&stranger, &rid, &hashes(&s, 1));
}

#[test]
#[should_panic(expected = "Customer evidence can only be submitted for pending refunds")]
fn test_submit_customer_evidence_rejected_after_approval() {
    let s = setup();
    let rid = request(&s, DEFECTIVE);
    s.refund_client
        .submit_customer_evidence(&s.customer, &rid, &hashes(&s, 1));
    s.refund_client.approve_refund(&s.admin, &rid);
    s.refund_client
        .submit_customer_evidence(&s.customer, &rid, &hashes(&s, 1));
}

#[test]
#[should_panic(expected = "Too many evidence items")]
fn test_submit_customer_evidence_rejects_too_many_items() {
    let s = setup();
    let rid = request(&s, DEFECTIVE);
    s.refund_client
        .submit_customer_evidence(&s.customer, &rid, &hashes(&s, 11));
}

// ===========================================================================
//  approval gates
// ===========================================================================

#[test]
#[should_panic(expected = "InsufficientEvidence")]
fn test_approve_fails_without_required_evidence() {
    let s = setup();
    s.refund_client.set_required_evidence(&s.merchant, &DEFECTIVE, &1);
    let rid = request(&s, DEFECTIVE);
    s.refund_client.approve_refund(&s.admin, &rid);
}

#[test]
#[should_panic(expected = "InsufficientEvidence")]
fn test_approve_fails_with_fewer_items_than_required() {
    let s = setup();
    s.refund_client.set_required_evidence(&s.merchant, &DEFECTIVE, &2);
    let rid = request(&s, DEFECTIVE);
    s.refund_client
        .submit_customer_evidence(&s.customer, &rid, &hashes(&s, 1));
    s.refund_client.approve_refund(&s.admin, &rid);
}

#[test]
fn test_approve_succeeds_once_required_evidence_submitted() {
    let s = setup();
    s.refund_client.set_required_evidence(&s.merchant, &DEFECTIVE, &2);
    let rid = request(&s, DEFECTIVE);
    s.refund_client
        .submit_customer_evidence(&s.customer, &rid, &hashes(&s, 2));
    s.refund_client.approve_refund(&s.admin, &rid);
    assert_eq!(status(&s, rid), RefundStatus::Approved);
}

#[test]
fn test_requirement_only_applies_to_its_reason_code() {
    let s = setup();
    s.refund_client.set_required_evidence(&s.merchant, &DEFECTIVE, &1);
    // NOT_DELIVERED has no requirement, so approval needs no evidence.
    let rid = request(&s, NOT_DELIVERED);
    s.refund_client.approve_refund(&s.admin, &rid);
    assert_eq!(status(&s, rid), RefundStatus::Approved);
}

#[test]
fn test_requirement_removed_no_longer_blocks_approval() {
    let s = setup();
    s.refund_client.set_required_evidence(&s.merchant, &DEFECTIVE, &1);
    let rid = request(&s, DEFECTIVE);
    s.refund_client.set_required_evidence(&s.merchant, &DEFECTIVE, &0);
    s.refund_client.approve_refund(&s.admin, &rid);
    assert_eq!(status(&s, rid), RefundStatus::Approved);
}

#[test]
fn test_required_evidence_blocks_request_time_auto_approval() {
    let s = setup();
    // Threshold would auto-approve this amount, but the reason requires evidence.
    s.refund_client
        .set_auto_approve_threshold(&s.merchant, &(PAYMENT_AMOUNT * 10));
    s.refund_client.set_required_evidence(&s.merchant, &DEFECTIVE, &1);

    let rid = request(&s, DEFECTIVE);
    assert_eq!(status(&s, rid), RefundStatus::Requested);
    assert_eq!(s.refund_client.get_refund(&rid).auto_approved_source, None);
}

#[test]
fn test_batch_approve_skips_refunds_missing_evidence() {
    let s = setup();
    s.refund_client.set_required_evidence(&s.merchant, &DEFECTIVE, &1);
    let missing = request(&s, DEFECTIVE);
    let provided = request(&s, DEFECTIVE);
    s.refund_client
        .submit_customer_evidence(&s.customer, &provided, &hashes(&s, 1));

    let mut ids = Vec::new(&s.env);
    ids.push_back(missing);
    ids.push_back(provided);
    let result = s.refund_client.batch_approve_refunds(&s.admin, &ids);

    assert_eq!(result.processed.len(), 1);
    assert_eq!(result.processed.get(0), Some(provided));
    assert_eq!(result.skipped.len(), 1);
    assert_eq!(result.skipped.get(0), Some(missing));
    assert_eq!(status(&s, missing), RefundStatus::Requested);
    assert_eq!(status(&s, provided), RefundStatus::Approved);
}
