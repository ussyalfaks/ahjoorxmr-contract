#![cfg(test)]
use super::*;
use soroban_sdk::token::Client as TokenClient;
use soroban_sdk::token::StellarAssetClient as TokenAdminClient;
use soroban_sdk::{testutils::Address as _, testutils::Ledger, Address, Env};

const DAY: u64 = 86_400;
const OLD_AMOUNT: i128 = 100;
const NEW_AMOUNT: i128 = 150;
const INTERVAL_DAYS: u64 = 30;
const INTERVAL: u64 = INTERVAL_DAYS * DAY;
const NOTICE: u64 = 7 * DAY;
const PLAN_ID: u32 = 1;

struct PriceSetup<'a> {
    env: Env,
    client: AhjoorPaymentsContractClient<'a>,
    admin: Address,
    token_addr: Address,
    token_client: TokenClient<'a>,
    subscriber: Address,
    merchant: Address,
}

fn price_setup<'a>() -> PriceSetup<'a> {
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

    client.set_subscription_plan(
        &admin,
        &PLAN_ID,
        &merchant,
        &token_addr,
        &OLD_AMOUNT,
        &INTERVAL_DAYS,
        &true,
        &0u32,
    );

    PriceSetup {
        env,
        client,
        admin,
        token_addr,
        token_client,
        subscriber,
        merchant,
    }
}

/// Advances both the clock and the ledger sequence, keeping them in step (5s ledgers).
fn advance(s: &PriceSetup, seconds: u64) {
    let ts = s.env.ledger().timestamp();
    let seq = s.env.ledger().sequence();
    s.env.ledger().set_timestamp(ts + seconds);
    s.env.ledger().set_sequence_number(seq + (seconds / 5) as u32);
}

/// Creates a subscription already attached to `PLAN_ID`, with no prorated credit.
fn create_planned_sub(s: &PriceSetup) -> u32 {
    let id = s.client.create_subscription(
        &s.subscriber,
        &s.merchant,
        &OLD_AMOUNT,
        &s.token_addr,
        &INTERVAL,
        &0,
    );
    // Attach after the current period has elapsed so no prorated credit is owed.
    advance(s, INTERVAL + DAY);
    s.client.change_subscription_plan(&id, &PLAN_ID);
    id
}

#[test]
fn test_price_change_notice_defaults_and_is_admin_configurable() {
    let s = price_setup();
    assert_eq!(s.client.get_price_change_notice_seconds(), 7 * DAY);

    s.client.set_price_change_notice_seconds(&s.admin, &NOTICE);
    assert_eq!(s.client.get_price_change_notice_seconds(), NOTICE);
}

#[test]
fn test_scheduled_price_applies_to_existing_subscriber_after_notice() {
    let s = price_setup();
    let id = create_planned_sub(&s);

    s.client.set_price_change_notice_seconds(&s.admin, &NOTICE);
    s.client.schedule_plan_price_change(&s.merchant, &PLAN_ID, &NEW_AMOUNT);

    // Within the notice period the old price is still charged.
    s.client.charge_subscription(&id);
    assert_eq!(s.token_client.balance(&s.subscriber), 10_000 - OLD_AMOUNT);
    assert_eq!(s.client.get_subscription_plan(&PLAN_ID).amount, OLD_AMOUNT);

    // First charge after the notice period uses the new price.
    advance(&s, INTERVAL);
    s.client.charge_subscription(&id);
    assert_eq!(
        s.token_client.balance(&s.subscriber),
        10_000 - OLD_AMOUNT - NEW_AMOUNT
    );
    assert_eq!(s.client.get_subscription_plan(&PLAN_ID).amount, NEW_AMOUNT);
    assert_eq!(s.client.get_subscription(&id).amount, NEW_AMOUNT);
}

#[test]
fn test_subscriber_can_cancel_during_notice_without_charge() {
    let s = price_setup();
    let id = create_planned_sub(&s);
    let balance_before = s.token_client.balance(&s.subscriber);

    s.client.schedule_plan_price_change(&s.merchant, &PLAN_ID, &NEW_AMOUNT);
    s.client.cancel_subscription(&s.subscriber, &id);

    assert_eq!(s.token_client.balance(&s.subscriber), balance_before);

    advance(&s, NOTICE + INTERVAL);
    assert!(s.client.try_charge_subscription(&id).is_err());
    assert_eq!(s.token_client.balance(&s.subscriber), balance_before);
}

#[test]
fn test_only_plan_merchant_can_schedule_price_change() {
    let s = price_setup();
    let other = Address::generate(&s.env);

    assert!(s
        .client
        .try_schedule_plan_price_change(&other, &PLAN_ID, &NEW_AMOUNT)
        .is_err());
}

#[test]
fn test_schedule_rejects_non_positive_amount() {
    let s = price_setup();

    assert!(s
        .client
        .try_schedule_plan_price_change(&s.merchant, &PLAN_ID, &0)
        .is_err());
}
