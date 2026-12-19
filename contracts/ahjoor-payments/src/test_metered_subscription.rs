#![cfg(test)]
//! Tests for usage-based metered subscriptions (#1158):
//! `create_metered_subscription`, `report_usage`, `get_metered_usage` and
//! the period-end charge in `charge_subscription`.

use super::*;
use soroban_sdk::token::Client as TokenClient;
use soroban_sdk::token::StellarAssetClient as TokenAdminClient;
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    Address, Env,
};

const UNIT_PRICE: i128 = 5;
const CAP: i128 = 100;
const INTERVAL: u64 = 30 * 24 * 60 * 60;

// ---------------------------------------------------------------------------
//  Test harness
// ---------------------------------------------------------------------------

struct Setup<'a> {
    env: Env,
    client: AhjoorPaymentsContractClient<'a>,
    token_addr: Address,
    token_client: TokenClient<'a>,
    merchant: Address,
    subscriber: Address,
}

fn setup<'a>() -> Setup<'a> {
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
    let tac = TokenAdminClient::new(&env, &token_addr);

    client.initialize(&admin, &fee_recipient, &0u32);
    client.set_min_collateral(&0i128);

    let merchant = Address::generate(&env);
    let subscriber = Address::generate(&env);

    tac.mint(&subscriber, &100_000);
    tac.mint(&merchant, &10_000_000);

    Setup {
        env,
        client,
        token_addr,
        token_client,
        merchant,
        subscriber,
    }
}

fn create_metered(s: &Setup<'_>) -> u32 {
    s.client.create_metered_subscription(
        &s.subscriber,
        &s.merchant,
        &s.token_addr,
        &INTERVAL,
        &UNIT_PRICE,
        &CAP,
    )
}

fn create_fixed(s: &Setup<'_>) -> u32 {
    s.client.create_subscription(
        &s.subscriber,
        &s.merchant,
        &100i128,
        &s.token_addr,
        &INTERVAL,
        &0u32,
    )
}

/// Move the ledger clock past one billing interval.
fn advance_one_period(s: &Setup<'_>) {
    let now = s.env.ledger().timestamp();
    s.env.ledger().set_timestamp(now + INTERVAL);
}

// ---------------------------------------------------------------------------
//  Happy path
// ---------------------------------------------------------------------------

#[test]
fn test_report_usage_accumulates_and_projects_charge() {
    let s = setup();
    let sub = create_metered(&s);

    s.client.report_usage(&s.merchant, &sub, &10u64);
    let usage = s.client.get_metered_usage(&sub);
    assert_eq!(usage.subscription_id, sub);
    assert_eq!(usage.units, 10);
    assert_eq!(usage.unit_price, UNIT_PRICE);
    assert_eq!(usage.cap_per_period, CAP);
    assert_eq!(usage.projected_charge, 50);

    s.client.report_usage(&s.merchant, &sub, &4u64);
    let usage = s.client.get_metered_usage(&sub);
    assert_eq!(usage.units, 14);
    assert_eq!(usage.projected_charge, 70);
}

#[test]
fn test_period_end_charge_is_units_times_price() {
    let s = setup();
    let sub = create_metered(&s);
    s.client.report_usage(&s.merchant, &sub, &14u64);

    let subscriber_before = s.token_client.balance(&s.subscriber);
    let merchant_before = s.token_client.balance(&s.merchant);

    s.client.charge_subscription(&sub);

    assert_eq!(
        subscriber_before - s.token_client.balance(&s.subscriber),
        70
    );
    assert_eq!(s.token_client.balance(&s.merchant) - merchant_before, 70);

    // Usage is consumed by the charge.
    let usage = s.client.get_metered_usage(&sub);
    assert_eq!(usage.units, 0);
    assert_eq!(usage.projected_charge, 0);
}

#[test]
fn test_period_end_charge_is_capped() {
    let s = setup();
    let sub = create_metered(&s);
    // 1_000 units * 5 = 5_000, well above the 100 cap.
    s.client.report_usage(&s.merchant, &sub, &1_000u64);
    assert_eq!(s.client.get_metered_usage(&sub).projected_charge, CAP);

    let subscriber_before = s.token_client.balance(&s.subscriber);
    s.client.charge_subscription(&sub);
    assert_eq!(
        subscriber_before - s.token_client.balance(&s.subscriber),
        CAP
    );
}

#[test]
fn test_next_period_charges_only_new_usage() {
    let s = setup();
    let sub = create_metered(&s);

    s.client.report_usage(&s.merchant, &sub, &3u64);
    s.client.charge_subscription(&sub);

    advance_one_period(&s);
    s.client.report_usage(&s.merchant, &sub, &2u64);

    let subscriber_before = s.token_client.balance(&s.subscriber);
    s.client.charge_subscription(&sub);
    assert_eq!(
        subscriber_before - s.token_client.balance(&s.subscriber),
        10
    );
}

#[test]
fn test_charge_with_no_usage_takes_nothing() {
    let s = setup();
    let sub = create_metered(&s);

    let subscriber_before = s.token_client.balance(&s.subscriber);
    s.client.charge_subscription(&sub);
    assert_eq!(s.token_client.balance(&s.subscriber), subscriber_before);

    let stored = s.client.get_subscription(&sub);
    assert_eq!(stored.charges_count, 1);
}

// ---------------------------------------------------------------------------
//  Error branches
// ---------------------------------------------------------------------------

#[test]
fn test_create_rejects_non_positive_unit_price() {
    let s = setup();
    let res = s.client.try_create_metered_subscription(
        &s.subscriber,
        &s.merchant,
        &s.token_addr,
        &INTERVAL,
        &0i128,
        &CAP,
    );
    assert_eq!(res, Err(Ok(MeteredError::InvalidMeteredTerms.into())));
}

#[test]
fn test_create_rejects_non_positive_cap() {
    let s = setup();
    let res = s.client.try_create_metered_subscription(
        &s.subscriber,
        &s.merchant,
        &s.token_addr,
        &INTERVAL,
        &UNIT_PRICE,
        &0i128,
    );
    assert_eq!(res, Err(Ok(MeteredError::InvalidMeteredTerms.into())));
}

#[test]
fn test_report_usage_rejects_fixed_subscription() {
    let s = setup();
    let fixed = create_fixed(&s);
    let res = s.client.try_report_usage(&s.merchant, &fixed, &1u64);
    assert_eq!(res, Err(Ok(MeteredError::NotMeteredSubscription.into())));
}

#[test]
fn test_get_metered_usage_rejects_fixed_subscription() {
    let s = setup();
    let fixed = create_fixed(&s);
    let res = s.client.try_get_metered_usage(&fixed);
    assert_eq!(res, Err(Ok(MeteredError::NotMeteredSubscription.into())));
}

#[test]
fn test_report_usage_rejects_non_merchant() {
    let s = setup();
    let sub = create_metered(&s);
    let res = s.client.try_report_usage(&s.subscriber, &sub, &1u64);
    assert_eq!(res, Err(Ok(MeteredError::NotSubscriptionMerchant.into())));
}

#[test]
fn test_report_usage_rejects_zero_units() {
    let s = setup();
    let sub = create_metered(&s);
    let res = s.client.try_report_usage(&s.merchant, &sub, &0u64);
    assert_eq!(res, Err(Ok(MeteredError::InvalidUsageUnits.into())));
}

#[test]
fn test_report_usage_rejects_cancelled_subscription() {
    let s = setup();
    let sub = create_metered(&s);
    s.client.cancel_subscription(&s.subscriber, &sub);
    let res = s.client.try_report_usage(&s.merchant, &sub, &1u64);
    assert_eq!(res, Err(Ok(MeteredError::SubscriptionCancelled.into())));
}

#[test]
fn test_report_usage_rejects_overflow() {
    let s = setup();
    let sub = create_metered(&s);
    s.client.report_usage(&s.merchant, &sub, &u64::MAX);
    let res = s.client.try_report_usage(&s.merchant, &sub, &1u64);
    assert_eq!(res, Err(Ok(MeteredError::UsageOverflow.into())));
}
