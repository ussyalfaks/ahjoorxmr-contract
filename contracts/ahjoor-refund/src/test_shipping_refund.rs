#![cfg(test)]
use super::*;
use soroban_sdk::token::Client as TokenClient;
use soroban_sdk::token::StellarAssetClient as TokenAdminClient;
use soroban_sdk::{testutils::Address as _, Address, Env, String};

use ahjoor_payments::{AhjoorPaymentsContract, AhjoorPaymentsContractClient};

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

fn create_completed_payment<'a>(
    s: &TestSetup<'a>,
    customer: &Address,
    merchant: &Address,
    amount: i128,
) -> u32 {
    s.token_admin_client.mint(customer, &(amount * 2));
    let pid =
        s.payment_client
            .create_payment(customer, merchant, &amount, &s.token_addr, &None, &None, &None);
    s.payment_client.complete_payment(&pid);
    pid
}

fn request<'a>(s: &TestSetup<'a>, customer: &Address, pid: u32, amount: i128) -> u32 {
    s.token_admin_client.mint(customer, &amount);
    s.refund_client.request_refund(
        customer,
        &pid,
        &amount,
        &String::from_str(&s.env, "Item returned"),
        &0u32,
    )
}

#[test]
fn test_shipping_defaults_to_refundable() {
    let s = setup();
    let customer = Address::generate(&s.env);
    let merchant = Address::generate(&s.env);
    let pid = create_completed_payment(&s, &customer, &merchant, 1_000);

    s.refund_client.set_payment_shipping_amount(&merchant, &pid, &200i128);
    assert_eq!(s.refund_client.get_payment_shipping_amount(&pid), 200);
    assert!(!s.refund_client.get_shipping_non_refundable(&merchant));

    // Without the merchant policy, shipping stays refundable.
    let quote = s.refund_client.quote_refund(&pid, &1_000i128);
    assert_eq!(quote.shipping_amount, 200);
    assert_eq!(quote.shipping_excluded, 0);
    assert_eq!(quote.refundable_remaining, 1_000);
    assert_eq!(quote.quoted_amount, 1_000);
    assert_eq!(s.refund_client.get_refundable_remaining(&pid), 1_000);
}

#[test]
fn test_non_refundable_policy_excludes_shipping_from_quote_and_remaining() {
    let s = setup();
    let customer = Address::generate(&s.env);
    let merchant = Address::generate(&s.env);
    let pid = create_completed_payment(&s, &customer, &merchant, 1_000);

    s.refund_client.set_payment_shipping_amount(&merchant, &pid, &200i128);
    s.refund_client.set_shipping_non_refundable(&merchant, &true);
    assert!(s.refund_client.get_shipping_non_refundable(&merchant));

    let quote = s.refund_client.quote_refund(&pid, &1_000i128);
    assert_eq!(quote.requested_amount, 1_000);
    assert_eq!(quote.shipping_amount, 200);
    assert_eq!(quote.shipping_excluded, 200);
    assert_eq!(quote.refundable_remaining, 800);
    assert_eq!(quote.quoted_amount, 800);
    assert_eq!(s.refund_client.get_refundable_remaining(&pid), 800);

    // A smaller request is quoted as-is.
    assert_eq!(s.refund_client.quote_refund(&pid, &300i128).quoted_amount, 300);
}

#[test]
fn test_refund_request_is_capped_to_exclude_shipping() {
    let s = setup();
    let customer = Address::generate(&s.env);
    let merchant = Address::generate(&s.env);
    let pid = create_completed_payment(&s, &customer, &merchant, 1_000);

    s.refund_client.set_payment_shipping_amount(&merchant, &pid, &200i128);
    s.refund_client.set_shipping_non_refundable(&merchant, &true);

    // Customer asks for the full payment; only the item price is refunded.
    let refund_id = request(&s, &customer, pid, 1_000);
    assert_eq!(s.refund_client.get_refund(&refund_id).amount, 800);

    s.refund_client.approve_refund(&s.admin, &refund_id);
    let customer_before = s.token_client.balance(&customer);
    s.refund_client.process_refund(&s.admin, &refund_id);
    assert_eq!(s.token_client.balance(&customer), customer_before + 800);
    assert_eq!(s.refund_client.get_refundable_remaining(&pid), 0);
}

#[test]
#[should_panic]
fn test_refund_beyond_shipping_exclusive_ceiling_is_rejected() {
    let s = setup();
    let customer = Address::generate(&s.env);
    let merchant = Address::generate(&s.env);
    let pid = create_completed_payment(&s, &customer, &merchant, 1_000);

    s.refund_client.set_payment_shipping_amount(&merchant, &pid, &200i128);
    s.refund_client.set_shipping_non_refundable(&merchant, &true);

    let refund_id = request(&s, &customer, pid, 800);
    s.refund_client.approve_refund(&s.admin, &refund_id);
    s.refund_client.process_refund(&s.admin, &refund_id);

    // The 800 ceiling is exhausted; nothing (not even shipping) remains refundable.
    request(&s, &customer, pid, 1);
}

#[test]
fn test_shipping_policy_off_again_restores_full_refund() {
    let s = setup();
    let customer = Address::generate(&s.env);
    let merchant = Address::generate(&s.env);
    let pid = create_completed_payment(&s, &customer, &merchant, 1_000);

    s.refund_client.set_payment_shipping_amount(&merchant, &pid, &200i128);
    s.refund_client.set_shipping_non_refundable(&merchant, &true);
    s.refund_client.set_shipping_non_refundable(&merchant, &false);

    let refund_id = request(&s, &customer, pid, 1_000);
    assert_eq!(s.refund_client.get_refund(&refund_id).amount, 1_000);
}

#[test]
#[should_panic]
fn test_only_payment_merchant_can_set_shipping() {
    let s = setup();
    let customer = Address::generate(&s.env);
    let merchant = Address::generate(&s.env);
    let other = Address::generate(&s.env);
    let pid = create_completed_payment(&s, &customer, &merchant, 1_000);

    s.refund_client.set_payment_shipping_amount(&other, &pid, &200i128);
}

#[test]
#[should_panic]
fn test_shipping_cannot_exceed_payment_amount() {
    let s = setup();
    let customer = Address::generate(&s.env);
    let merchant = Address::generate(&s.env);
    let pid = create_completed_payment(&s, &customer, &merchant, 1_000);

    s.refund_client.set_payment_shipping_amount(&merchant, &pid, &1_001i128);
}
