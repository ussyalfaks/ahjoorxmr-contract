#![cfg(test)]
use super::*;
use soroban_sdk::token::Client as TokenClient;
use soroban_sdk::token::StellarAssetClient as TokenAdminClient;
use soroban_sdk::{testutils::Address as _, testutils::Ledger, Address, Env};

const DAY: u64 = 86_400;
const AMOUNT: i128 = 100;
const INTERVAL: u64 = 30 * DAY;

struct PrepaySetup<'a> {
    env: Env,
    client: AhjoorPaymentsContractClient<'a>,
    token_addr: Address,
    token_client: TokenClient<'a>,
    subscriber: Address,
    merchant: Address,
}

fn prepay_setup<'a>() -> PrepaySetup<'a> {
    let env = Env::default();
    env.mock_all_auths_allowing_non_root_auth();
    env.ledger().set_timestamp(1_000_000);
    env.ledger().set_sequence_number(1_000);

    let contract_id = env.register(AhjoorPaymentsContract, ());
    let client = AhjoorPaymentsContractClient::new(&env, &contract_id);
    let admin = Address::generate(&env);
    let fee_recipient = Address::generate(&env);

    let token_addr = env
        .register_stellar_asset_contract_v2(admin.clone())
        .address();
    let token_client = TokenClient::new(&env, &token_addr);
    let token_admin = TokenAdminClient::new(&env, &token_addr);

    client.initialize(&admin, &fee_recipient, &0);

    let subscriber = Address::generate(&env);
    let merchant = Address::generate(&env);
    token_admin.mint(&subscriber, &10_000);

    PrepaySetup {
        env,
        client,
        token_addr,
        token_client,
        subscriber,
        merchant,
    }
}

fn create_sub(s: &PrepaySetup) -> u32 {
    s.client.create_subscription(
        &s.subscriber,
        &s.merchant,
        &AMOUNT,
        &s.token_addr,
        &INTERVAL,
        &0,
    )
}

#[test]
fn test_prepay_holds_balance_in_contract() {
    let s = prepay_setup();
    let id = create_sub(&s);

    let paid = s.client.prepay_subscription(&s.subscriber, &id, &3);

    assert_eq!(paid, AMOUNT * 3);
    assert_eq!(s.token_client.balance(&s.subscriber), 10_000 - AMOUNT * 3);
    assert_eq!(s.token_client.balance(&s.client.address), AMOUNT * 3);
}

#[test]
fn test_charge_draws_from_prepaid_balance_not_customer() {
    let s = prepay_setup();
    let id = create_sub(&s);
    s.client.prepay_subscription(&s.subscriber, &id, &2);
    let subscriber_after_prepay = s.token_client.balance(&s.subscriber);

    s.client.charge_subscription(&id);
    s.env.ledger().set_timestamp(1_000_000 + INTERVAL + 1);
    s.client.charge_subscription(&id);

    // Customer balance untouched by the two prepaid charges.
    assert_eq!(s.token_client.balance(&s.subscriber), subscriber_after_prepay);
    assert_eq!(s.token_client.balance(&s.merchant), AMOUNT * 2);
    assert_eq!(s.token_client.balance(&s.client.address), 0);
    assert_eq!(s.client.get_subscription(&id).charges_count, 2);
}

#[test]
fn test_charge_falls_back_to_customer_after_prepaid_periods() {
    let s = prepay_setup();
    let id = create_sub(&s);
    s.client.prepay_subscription(&s.subscriber, &id, &1);

    s.client.charge_subscription(&id);
    let after_prepaid = s.token_client.balance(&s.subscriber);
    s.env.ledger().set_timestamp(1_000_000 + INTERVAL + 1);
    s.client.charge_subscription(&id);

    assert_eq!(s.token_client.balance(&s.subscriber), after_prepaid - AMOUNT);
    assert_eq!(s.token_client.balance(&s.merchant), AMOUNT * 2);
}

#[test]
fn test_cancel_refunds_unused_prepaid_periods() {
    let s = prepay_setup();
    let id = create_sub(&s);
    s.client.prepay_subscription(&s.subscriber, &id, &3);

    // One period is consumed before cancellation.
    s.client.charge_subscription(&id);
    let before_cancel = s.token_client.balance(&s.subscriber);

    s.client.cancel_subscription(&s.subscriber, &id);

    assert_eq!(
        s.token_client.balance(&s.subscriber),
        before_cancel + AMOUNT * 2
    );
    assert_eq!(s.token_client.balance(&s.client.address), 0);
}

#[test]
fn test_prepay_discount_applies_and_is_merchant_configured() {
    let s = prepay_setup();
    let id = create_sub(&s);

    s.client.set_prepay_discount_bps(&s.merchant, &1_000);
    assert_eq!(s.client.get_prepay_discount_bps(&s.merchant), 1_000);

    let paid = s.client.prepay_subscription(&s.subscriber, &id, &4);
    assert_eq!(paid, AMOUNT * 4 * 9_000 / 10_000);

    // Merchant still receives the full per-period amount drawn from the
    // discounted prepayment, and nothing is pulled from the customer later.
    let subscriber_after_prepay = s.token_client.balance(&s.subscriber);
    s.client.charge_subscription(&id);
    assert_eq!(s.token_client.balance(&s.subscriber), subscriber_after_prepay);
}

#[test]
#[should_panic(expected = "Prepaid periods exceed max charges")]
fn test_prepay_rejects_more_periods_than_max_charges() {
    let s = prepay_setup();
    let id = s.client.create_subscription(
        &s.subscriber,
        &s.merchant,
        &AMOUNT,
        &s.token_addr,
        &INTERVAL,
        &2,
    );
    s.client.prepay_subscription(&s.subscriber, &id, &3);
}
