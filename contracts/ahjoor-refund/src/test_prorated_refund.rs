#![cfg(test)]
//! #1281: `request_prorated_refund` escrows the unused part of a cancelled
//! subscription's current period.
use super::*;
use ahjoor_payments::{AhjoorPaymentsContract, AhjoorPaymentsContractClient};
use soroban_sdk::testutils::{Address as _, Ledger};
use soroban_sdk::token::{Client as TokenClient, StellarAssetClient as TokenAdminClient};
use soroban_sdk::{Address, Env, String};

const DAY: u64 = 86_400;
const INTERVAL: u64 = 30 * DAY;
const SUB_AMOUNT: i128 = 300;
const PAYMENT_AMOUNT: i128 = 500;
const T0: u64 = 1_000_000;

struct Setup<'a> {
    env: Env,
    refund_client: AhjoorRefundContractClient<'a>,
    payment_client: AhjoorPaymentsContractClient<'a>,
    token_addr: Address,
    token_client: TokenClient<'a>,
    customer: Address,
    merchant: Address,
}

fn setup<'a>() -> Setup<'a> {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set_timestamp(T0);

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
            fee_recipient: Some(treasury),
            auto_reject_window_seconds: 0,
            appeal_window_seconds: 3_600,
            refund_tiers: None,
            refund_cooldown_seconds: 0,
            customer_cancel_window_seconds: 0,
        }),
    );

    let customer = Address::generate(&env);
    let merchant = Address::generate(&env);
    token_admin_client.mint(&customer, &10_000);

    Setup {
        env,
        refund_client,
        payment_client,
        token_addr,
        token_client,
        customer,
        merchant,
    }
}

/// Completed payment (refund target) plus a subscription charged once at `T0`.
/// Returns `(payment_id, subscription_id)`.
fn charged_subscription(s: &Setup) -> (u32, u32) {
    let payment_id = s.payment_client.create_payment(
        &s.customer,
        &s.merchant,
        &PAYMENT_AMOUNT,
        &s.token_addr,
        &None,
        &None,
        &None,
    );
    s.payment_client.complete_payment(&payment_id);

    let sub_id = s.payment_client.create_subscription(
        &s.customer,
        &s.merchant,
        &SUB_AMOUNT,
        &s.token_addr,
        &INTERVAL,
        &0,
    );
    s.payment_client.charge_subscription(&sub_id);
    (payment_id, sub_id)
}

fn reason(s: &Setup) -> String {
    String::from_str(&s.env, "Cancelled subscription")
}

#[test]
fn test_prorated_refund_escrows_unused_share_mid_period() {
    let s = setup();
    let (payment_id, sub_id) = charged_subscription(&s);

    // Cancel halfway through the paid period: half of the charge is unused.
    s.env.ledger().set_timestamp(T0 + INTERVAL / 2);
    s.payment_client.cancel_subscription(&s.customer, &sub_id);

    let contract_before = s.token_client.balance(&s.refund_client.address);
    let refund_id = s.refund_client.request_prorated_refund(
        &s.customer,
        &payment_id,
        &sub_id,
        &reason(&s),
        &0u32,
    );

    assert_eq!(refund_id, 0);
    assert_eq!(
        s.token_client.balance(&s.refund_client.address) - contract_before,
        SUB_AMOUNT / 2
    );
}

#[test]
fn test_prorated_refund_rejected_at_end_of_period() {
    let s = setup();
    let (payment_id, sub_id) = charged_subscription(&s);

    s.env.ledger().set_timestamp(T0 + INTERVAL);
    s.payment_client.cancel_subscription(&s.customer, &sub_id);

    let result = s.refund_client.try_request_prorated_refund(
        &s.customer,
        &payment_id,
        &sub_id,
        &reason(&s),
        &0u32,
    );
    assert!(result.is_err());
}

#[test]
fn test_prorated_refund_rejected_for_other_customer() {
    let s = setup();
    let (payment_id, sub_id) = charged_subscription(&s);

    s.env.ledger().set_timestamp(T0 + INTERVAL / 2);
    s.payment_client.cancel_subscription(&s.customer, &sub_id);

    let stranger = Address::generate(&s.env);
    let result = s.refund_client.try_request_prorated_refund(
        &stranger,
        &payment_id,
        &sub_id,
        &reason(&s),
        &0u32,
    );
    assert!(result.is_err());
}
