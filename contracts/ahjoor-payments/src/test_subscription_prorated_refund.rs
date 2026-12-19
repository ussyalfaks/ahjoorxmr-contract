#![cfg(test)]
//! #1281: Prorated refund amounts for cancelled subscriptions.
use super::*;
use soroban_sdk::token::StellarAssetClient as TokenAdminClient;
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    Address, Env,
};

const DAY: u64 = 86_400;
const AMOUNT: i128 = 300;
const INTERVAL: u64 = 30 * DAY;

struct Ctx<'a> {
    env: Env,
    client: AhjoorPaymentsContractClient<'a>,
    subscriber: Address,
    sub_id: u32,
    /// Timestamp of the last (and only) charge; the paid period starts here.
    t0: u64,
}

fn charged_subscription<'a>() -> Ctx<'a> {
    let env = Env::default();
    env.mock_all_auths_allowing_non_root_auth();
    env.ledger().set_timestamp(1_000_000);
    env.ledger().set_sequence_number(1_000);

    let contract_id = env.register(AhjoorPaymentsContract, ());
    let client = AhjoorPaymentsContractClient::new(&env, &contract_id);
    let admin = Address::generate(&env);
    let fee_recipient = Address::generate(&env);
    let token = env
        .register_stellar_asset_contract_v2(admin.clone())
        .address();
    client.initialize(&admin, &fee_recipient, &0);

    let subscriber = Address::generate(&env);
    let merchant = Address::generate(&env);
    TokenAdminClient::new(&env, &token).mint(&subscriber, &10_000);

    let sub_id =
        client.create_subscription(&subscriber, &merchant, &AMOUNT, &token, &INTERVAL, &0);
    let t0 = env.ledger().timestamp();
    client.charge_subscription(&sub_id);

    Ctx {
        env,
        client,
        subscriber,
        sub_id,
        t0,
    }
}

#[test]
fn test_prorated_refund_at_start_of_period_is_full_amount() {
    let s = charged_subscription();
    assert_eq!(
        s.client.get_prorated_refund_amount(&s.sub_id, &s.t0),
        AMOUNT
    );
}

#[test]
fn test_prorated_refund_in_middle_of_period_is_unused_share() {
    let s = charged_subscription();
    // 15 of 30 days unused -> half the amount.
    assert_eq!(
        s.client
            .get_prorated_refund_amount(&s.sub_id, &(s.t0 + INTERVAL / 2)),
        AMOUNT / 2
    );
    // 10 of 30 days unused -> one third.
    assert_eq!(
        s.client
            .get_prorated_refund_amount(&s.sub_id, &(s.t0 + INTERVAL - 10 * DAY)),
        AMOUNT / 3
    );
}

#[test]
fn test_prorated_refund_at_end_of_period_is_zero() {
    let s = charged_subscription();
    assert_eq!(
        s.client
            .get_prorated_refund_amount(&s.sub_id, &(s.t0 + INTERVAL)),
        0
    );
    assert_eq!(
        s.client
            .get_prorated_refund_amount(&s.sub_id, &(s.t0 + INTERVAL + DAY)),
        0
    );
}

#[test]
fn test_prorated_refund_is_zero_when_never_charged() {
    let s = charged_subscription();
    let merchant = Address::generate(&s.env);
    let token = s.client.get_subscription(&s.sub_id).token;
    let uncharged = s.client.create_subscription(
        &s.subscriber,
        &merchant,
        &AMOUNT,
        &token,
        &INTERVAL,
        &0,
    );
    assert_eq!(
        s.client.get_prorated_refund_amount(&uncharged, &s.t0),
        0
    );
}

#[test]
fn test_cancellation_records_time_for_prorated_refund() {
    let s = charged_subscription();
    let cancel_at = s.t0 + INTERVAL / 2;
    s.env.ledger().set_timestamp(cancel_at);
    s.client.cancel_subscription(&s.subscriber, &s.sub_id);

    assert_eq!(
        s.client.get_subscription_prorated_refund(&s.sub_id),
        (s.subscriber.clone(), AMOUNT / 2)
    );

    // A later second cancel does not move the recorded cancellation time.
    s.env.ledger().set_timestamp(s.t0 + INTERVAL - DAY);
    s.client.cancel_subscription(&s.subscriber, &s.sub_id);
    assert_eq!(
        s.client.get_subscription_prorated_refund(&s.sub_id),
        (s.subscriber.clone(), AMOUNT / 2)
    );
}

#[test]
fn test_prorated_refund_requires_cancellation() {
    let s = charged_subscription();
    assert!(s
        .client
        .try_get_subscription_prorated_refund(&s.sub_id)
        .is_err());
}
