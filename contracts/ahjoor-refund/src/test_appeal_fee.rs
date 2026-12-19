#![cfg(test)]
//! #1282: Appeal fee — collected on `appeal_refund`, refunded when
//! `resolve_appeal` overturns the rejection, forfeited to the fee recipient otherwise.
//!
//! Balances are asserted as deltas: `request_refund` escrows the refund amount
//! into the refund contract, so its absolute balance is not just the fee.
use super::*;
use ahjoor_payments::{AhjoorPaymentsContract, AhjoorPaymentsContractClient};
use soroban_sdk::testutils::Address as _;
use soroban_sdk::token::{Client as TokenClient, StellarAssetClient as TokenAdminClient};
use soroban_sdk::{Address, Env, String};

const APPEAL_WINDOW: u64 = 3_600;
const REFUND_AMOUNT: i128 = 250;
const APPEAL_FEE: i128 = 40;

struct Setup<'a> {
    env: Env,
    refund_client: AhjoorRefundContractClient<'a>,
    payment_client: AhjoorPaymentsContractClient<'a>,
    admin: Address,
    treasury: Address,
    token_addr: Address,
    token_client: TokenClient<'a>,
    token_admin_client: TokenAdminClient<'a>,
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
    let treasury = Address::generate(&env);
    let token_addr = env
        .register_stellar_asset_contract_v2(admin.clone())
        .address();
    let token_client = TokenClient::new(&env, &token_addr);
    let token_admin_client = TokenAdminClient::new(&env, &token_addr);

    payment_client.initialize(&admin, &admin, &0u32);
    refund_client.initialize(
        &admin,
        &payment_id,
        &86_400u64,
        &Some(RefundInitConfig {
            escrow_contract: None,
            refund_fee_bps: 0,
            fee_recipient: Some(treasury.clone()),
            auto_reject_window_seconds: 0,
            appeal_window_seconds: APPEAL_WINDOW,
            refund_tiers: None,
            refund_cooldown_seconds: 0,
            customer_cancel_window_seconds: 0,
        }),
    );

    let customer = Address::generate(&env);
    let merchant = Address::generate(&env);

    Setup {
        env,
        refund_client,
        payment_client,
        admin,
        treasury,
        token_addr,
        token_client,
        token_admin_client,
        customer,
        merchant,
    }
}

fn rejected_refund(s: &Setup) -> u32 {
    s.token_admin_client.mint(&s.customer, &1_000);
    let pid = s.payment_client.create_payment(
        &s.customer,
        &s.merchant,
        &500,
        &s.token_addr,
        &None,
        &None,
        &None,
    );
    s.payment_client.complete_payment(&pid);
    let refund_id = s.refund_client.request_refund(
        &s.customer,
        &pid,
        &REFUND_AMOUNT,
        &String::from_str(&s.env, "Item not received"),
        &0u32,
    );
    s.refund_client.reject_refund(
        &s.admin,
        &refund_id,
        &String::from_str(&s.env, "Insufficient evidence"),
    );
    refund_id
}

fn enable_fee(s: &Setup) {
    s.refund_client
        .set_appeal_fee(&s.admin, &s.token_addr, &APPEAL_FEE);
}

#[test]
fn test_no_fee_configured_by_default() {
    let s = setup();
    assert_eq!(s.refund_client.get_appeal_fee(), None);

    let refund_id = rejected_refund(&s);
    let customer_before = s.token_client.balance(&s.customer);
    let contract_before = s.token_client.balance(&s.refund_client.address);
    s.refund_client.appeal_refund(&s.customer, &refund_id);

    assert_eq!(s.token_client.balance(&s.customer), customer_before);
    assert_eq!(
        s.token_client.balance(&s.refund_client.address),
        contract_before
    );
}

#[test]
fn test_admin_configures_appeal_fee() {
    let s = setup();
    enable_fee(&s);
    assert_eq!(
        s.refund_client.get_appeal_fee(),
        Some((s.token_addr.clone(), APPEAL_FEE))
    );
}

#[test]
#[should_panic(expected = "Fee recipient must be set before enabling appeal fee")]
fn test_fee_requires_fee_recipient() {
    let s = setup();
    s.refund_client.set_fee_recipient(&s.admin, &None);
    enable_fee(&s);
}

#[test]
#[should_panic(expected = "Appeal fee cannot be negative")]
fn test_negative_fee_panics() {
    let s = setup();
    s.refund_client.set_appeal_fee(&s.admin, &s.token_addr, &-1);
}

#[test]
fn test_zero_fee_disables_collection() {
    let s = setup();
    enable_fee(&s);
    s.refund_client.set_appeal_fee(&s.admin, &s.token_addr, &0);
    let refund_id = rejected_refund(&s);
    let before = s.token_client.balance(&s.customer);
    s.refund_client.appeal_refund(&s.customer, &refund_id);
    assert_eq!(s.token_client.balance(&s.customer), before);
}

#[test]
#[should_panic]
fn test_non_admin_cannot_set_appeal_fee() {
    let s = setup();
    let stranger = Address::generate(&s.env);
    s.refund_client
        .set_appeal_fee(&stranger, &s.token_addr, &APPEAL_FEE);
}

#[test]
fn test_appeal_collects_fee_from_customer() {
    let s = setup();
    enable_fee(&s);
    let refund_id = rejected_refund(&s);

    let customer_before = s.token_client.balance(&s.customer);
    let contract_before = s.token_client.balance(&s.refund_client.address);
    s.refund_client.appeal_refund(&s.customer, &refund_id);

    assert_eq!(
        s.token_client.balance(&s.customer),
        customer_before - APPEAL_FEE
    );
    assert_eq!(
        s.token_client.balance(&s.refund_client.address),
        contract_before + APPEAL_FEE
    );
}

#[test]
fn test_successful_appeal_refunds_fee() {
    let s = setup();
    enable_fee(&s);
    let refund_id = rejected_refund(&s);

    let customer_before = s.token_client.balance(&s.customer);
    s.refund_client.appeal_refund(&s.customer, &refund_id);
    s.refund_client.resolve_appeal(&s.admin, &refund_id, &true);

    // Customer gets the refund amount plus the appeal fee back: net +REFUND_AMOUNT.
    assert_eq!(
        s.token_client.balance(&s.customer),
        customer_before + REFUND_AMOUNT
    );
    assert_eq!(s.token_client.balance(&s.treasury), 0);
}

#[test]
fn test_failed_appeal_forfeits_fee_to_treasury() {
    let s = setup();
    enable_fee(&s);
    let refund_id = rejected_refund(&s);

    let customer_before = s.token_client.balance(&s.customer);
    s.refund_client.appeal_refund(&s.customer, &refund_id);
    s.refund_client.resolve_appeal(&s.admin, &refund_id, &false);

    // Final rejection returns only the escrowed refund amount; the fee is forfeited.
    assert_eq!(
        s.token_client.balance(&s.customer),
        customer_before - APPEAL_FEE + REFUND_AMOUNT
    );
    assert_eq!(s.token_client.balance(&s.treasury), APPEAL_FEE);
    assert_eq!(
        s.refund_client.get_refund(&refund_id).status,
        RefundStatus::Rejected
    );
}

#[test]
fn test_fee_is_locked_per_appeal_when_config_changes() {
    let s = setup();
    enable_fee(&s);
    let refund_id = rejected_refund(&s);
    s.refund_client.appeal_refund(&s.customer, &refund_id);

    // Admin changes the fee after the appeal was filed: the paid amount must not change.
    s.refund_client
        .set_appeal_fee(&s.admin, &s.token_addr, &(APPEAL_FEE * 10));

    let customer_before = s.token_client.balance(&s.customer);
    s.refund_client.resolve_appeal(&s.admin, &refund_id, &true);
    assert_eq!(
        s.token_client.balance(&s.customer),
        customer_before + REFUND_AMOUNT + APPEAL_FEE
    );
}

#[test]
fn test_forfeit_without_recipient_keeps_fee_in_contract() {
    let s = setup();
    enable_fee(&s);
    let refund_id = rejected_refund(&s);
    let contract_before = s.token_client.balance(&s.refund_client.address);
    s.refund_client.appeal_refund(&s.customer, &refund_id);

    s.refund_client.set_fee_recipient(&s.admin, &None);
    s.refund_client.resolve_appeal(&s.admin, &refund_id, &false);

    // Escrow leaves on final rejection; the appeal fee stays in the contract.
    assert_eq!(s.token_client.balance(&s.treasury), 0);
    assert_eq!(
        s.token_client.balance(&s.refund_client.address),
        contract_before + APPEAL_FEE - REFUND_AMOUNT
    );
}
