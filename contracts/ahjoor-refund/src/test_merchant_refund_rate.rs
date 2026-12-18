#![cfg(test)]
//! #1276: Period-scoped merchant refund rate via `get_merchant_refund_rate`.
use super::*;
use ahjoor_payments::{AhjoorPaymentsContract, AhjoorPaymentsContractClient};
use soroban_sdk::testutils::{Address as _, Ledger};
use soroban_sdk::token::StellarAssetClient;
use soroban_sdk::{Address, Env, String};

struct Setup<'a> {
    env: Env,
    refund: AhjoorRefundContractClient<'a>,
    payments: AhjoorPaymentsContractClient<'a>,
    customer: Address,
    merchant: Address,
    token: Address,
}

fn setup<'a>() -> Setup<'a> {
    let env = Env::default();
    env.mock_all_auths();
    let payments =
        AhjoorPaymentsContractClient::new(&env, &env.register(AhjoorPaymentsContract, ()));
    let refund = AhjoorRefundContractClient::new(&env, &env.register(AhjoorRefundContract, ()));
    let admin = Address::generate(&env);
    let token = env.register_stellar_asset_contract_v2(admin.clone()).address();
    payments.initialize(&admin, &admin, &0u32);
    refund.initialize(&admin, &payments.address, &86_400u64, &None);
    let customer = Address::generate(&env);
    StellarAssetClient::new(&env, &token).mint(&customer, &1_000_000);
    let merchant = Address::generate(&env);
    Setup {
        env,
        refund,
        payments,
        customer,
        merchant,
        token,
    }
}

fn set_ledger(env: &Env, sequence: u32) {
    env.ledger().with_mut(|l| l.sequence_number = sequence);
}

/// Creates and completes a payment for `merchant` at the current ledger.
fn payment_for(s: &Setup, merchant: &Address) -> u32 {
    let pid = s
        .payments
        .create_payment(&s.customer, merchant, &100, &s.token, &None, &None, &None);
    s.payments.complete_payment(&pid);
    pid
}

fn refund_payment(s: &Setup, payment_id: u32) {
    s.refund.request_refund(
        &s.customer,
        &payment_id,
        &100,
        &String::from_str(&s.env, "not as described"),
        &0u32,
    );
}

#[test]
fn test_refund_rate_counts_refunds_and_payments_in_window() {
    let s = setup();

    // Ledger 100: two payments, one refund.
    set_ledger(&s.env, 100);
    let p1 = payment_for(&s, &s.merchant);
    payment_for(&s, &s.merchant);
    refund_payment(&s, p1);

    // Ledger 200: three payments, one refund.
    set_ledger(&s.env, 200);
    let p3 = payment_for(&s, &s.merchant);
    payment_for(&s, &s.merchant);
    payment_for(&s, &s.merchant);
    refund_payment(&s, p3);

    // Ledger 300: one payment, no refund.
    set_ledger(&s.env, 300);
    payment_for(&s, &s.merchant);

    // Before any activity.
    assert_eq!(s.refund.get_merchant_refund_rate(&s.merchant, &0, &99), (0, 0, 0));
    // Only ledger 100: 1 refund / 2 payments = 50%.
    assert_eq!(
        s.refund.get_merchant_refund_rate(&s.merchant, &100, &100),
        (1, 2, 5_000)
    );
    // Both refund-bearing ledgers: 2 / 5 = 40%.
    assert_eq!(
        s.refund.get_merchant_refund_rate(&s.merchant, &100, &200),
        (2, 5, 4_000)
    );
    // Bounds are inclusive: ledger 200 refund and payments at 200 and 300 count.
    assert_eq!(
        s.refund.get_merchant_refund_rate(&s.merchant, &150, &300),
        (1, 4, 2_500)
    );
    // Payments without refunds give a 0 rate.
    assert_eq!(
        s.refund.get_merchant_refund_rate(&s.merchant, &300, &300),
        (0, 1, 0)
    );
}

#[test]
fn test_refund_rate_ignores_other_merchants() {
    let s = setup();
    let other = Address::generate(&s.env);

    set_ledger(&s.env, 100);
    let pid = payment_for(&s, &s.merchant);
    payment_for(&s, &other);
    payment_for(&s, &other);
    refund_payment(&s, pid);

    assert_eq!(
        s.refund.get_merchant_refund_rate(&s.merchant, &0, &1_000),
        (1, 1, 10_000)
    );
    assert_eq!(
        s.refund.get_merchant_refund_rate(&other, &0, &1_000),
        (0, 2, 0)
    );
}

#[test]
fn test_refund_rate_zero_when_no_payments() {
    let s = setup();
    assert_eq!(s.refund.get_merchant_refund_rate(&s.merchant, &0, &1_000), (0, 0, 0));
}

#[test]
#[should_panic(expected = "InvalidLedgerRange")]
fn test_refund_rate_rejects_inverted_range() {
    let s = setup();
    s.refund.get_merchant_refund_rate(&s.merchant, &200, &100);
}

#[test]
#[should_panic(expected = "LedgerRangeTooLarge")]
fn test_refund_rate_rejects_window_over_max() {
    let s = setup();
    s.refund
        .get_merchant_refund_rate(&s.merchant, &0, &(MAX_REFUND_RATE_WINDOW_LEDGERS + 1));
}

#[test]
fn test_refund_rate_accepts_window_at_max() {
    let s = setup();
    assert_eq!(
        s.refund
            .get_merchant_refund_rate(&s.merchant, &0, &MAX_REFUND_RATE_WINDOW_LEDGERS),
        (0, 0, 0)
    );
}
