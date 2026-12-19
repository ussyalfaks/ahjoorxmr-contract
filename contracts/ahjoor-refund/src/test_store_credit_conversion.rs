#![cfg(test)]
//! #1278: Expired store credit converts back into a token refund paid from the
//! merchant's available canonical reserve. Covers per-voucher and merchant-wide
//! opt-in, the conversion event, and the insufficient-reserve path.
extern crate std;

use super::*;
use ahjoor_payments::{AhjoorPaymentsContract, AhjoorPaymentsContractClient};
use soroban_sdk::testutils::{Address as _, Events, Ledger};
use soroban_sdk::token::{Client as TokenClient, StellarAssetClient as TokenAdminClient};
use soroban_sdk::{Address, Env, IntoVal, String, Symbol};

const REFUND_AMOUNT: i128 = 250;
const CREDIT_AMOUNT: i128 = 250;
const VALIDITY_LEDGERS: u64 = 100;

struct Setup<'a> {
    env: Env,
    refund_client: AhjoorRefundContractClient<'a>,
    payment_client: AhjoorPaymentsContractClient<'a>,
    admin: Address,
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
    let token_addr = env.register_stellar_asset_contract_v2(admin.clone()).address();
    let token_client = TokenClient::new(&env, &token_addr);
    let token_admin_client = TokenAdminClient::new(&env, &token_addr);

    payment_client.initialize(&admin, &admin, &0u32);
    refund_client.initialize(
        &admin,
        &payment_id,
        &86_400u64,
        &None::<RefundInitConfig>,
    );

    Setup {
        customer: Address::generate(&env),
        merchant: Address::generate(&env),
        env,
        refund_client,
        payment_client,
        admin,
        token_addr,
        token_client,
        token_admin_client,
    }
}

/// Seeds the canonical reserve token; `set_reserve_config` double-authorises the
/// admin and trips `mock_all_auths`, so the storage is written directly.
fn set_reserve_token(s: &Setup) {
    s.env.as_contract(&s.refund_client.address, || {
        s.env
            .storage()
            .instance()
            .set(&DataKey2::ReserveToken, &s.token_addr);
    });
}

/// Deposits `amount` into the merchant's canonical reserve.
fn fund_reserve(s: &Setup, amount: i128) {
    set_reserve_token(s);
    s.token_admin_client.mint(&s.merchant, &amount);
    s.token_client.approve(
        &s.merchant,
        &s.refund_client.address,
        &amount,
        &(s.env.ledger().sequence() + 1_000),
    );
    s.refund_client.deposit_merchant_reserve(&s.merchant, &amount);
}

/// Issues a voucher for the merchant's customer and returns the expiry ledger.
fn issue_voucher(s: &Setup) -> u64 {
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
    let rid = s.refund_client.request_refund(
        &s.customer,
        &pid,
        &REFUND_AMOUNT,
        &String::from_str(&s.env, "Item not received"),
        &0u32,
    );
    let expiry = s.env.ledger().sequence() as u64 + VALIDITY_LEDGERS;
    s.refund_client
        .approve_refund_as_voucher(&s.admin, &rid, &CREDIT_AMOUNT, &expiry);
    expiry
}

/// Canonical (#334) reserve balance of the merchant, read from storage.
fn reserve_balance(s: &Setup) -> i128 {
    s.env.as_contract(&s.refund_client.address, || {
        s.env
            .storage()
            .persistent()
            .get(&DataKey2::MerchantReserveBalance(s.merchant.clone()))
            .unwrap_or(0)
    })
}

/// Moves the ledger past `expiry_ledger` so the credit is expired.
fn advance_past(s: &Setup, expiry_ledger: u64) {
    s.env.ledger().set_sequence((expiry_ledger + 1) as u32);
}

fn count_events(s: &Setup, topic: &str) -> usize {
    let name = Symbol::new(&s.env, topic);
    s.env
        .events()
        .all()
        .iter()
        .filter(|e| e.1 == (name.clone(),).into_val(&s.env))
        .count()
}

#[test]
fn test_convert_expired_credit_pays_token_refund_from_reserve() {
    let s = setup();
    fund_reserve(&s, 500);
    let expiry = issue_voucher(&s);
    s.refund_client
        .set_store_credit_conversion(&s.merchant, &s.customer, &true);
    advance_past(&s, expiry);

    let customer_before = s.token_client.balance(&s.customer);
    let paid = s
        .refund_client
        .convert_expired_store_credit(&s.merchant, &s.customer);

    assert_eq!(paid, CREDIT_AMOUNT);
    assert_eq!(
        s.token_client.balance(&s.customer),
        customer_before + CREDIT_AMOUNT
    );
    assert_eq!(reserve_balance(&s), 500 - CREDIT_AMOUNT);
    assert_eq!(
        s.refund_client
            .get_store_credit(&s.merchant, &s.customer)
            .credit_amount,
        0
    );
    assert_eq!(count_events(&s, "store_credit_converted"), 1);
}

#[test]
fn test_merchant_wide_opt_in_converts_without_per_voucher_flag() {
    let s = setup();
    fund_reserve(&s, 500);
    let expiry = issue_voucher(&s);
    s.refund_client
        .set_store_credit_conversion_default(&s.merchant, &true);
    assert!(s
        .refund_client
        .get_store_credit_conversion(&s.merchant, &s.customer));
    advance_past(&s, expiry);

    let paid = s
        .refund_client
        .convert_expired_store_credit(&s.merchant, &s.customer);
    assert_eq!(paid, CREDIT_AMOUNT);
}

#[test]
fn test_conversion_is_not_available_without_opt_in() {
    let s = setup();
    fund_reserve(&s, 500);
    let expiry = issue_voucher(&s);
    advance_past(&s, expiry);

    assert!(!s
        .refund_client
        .get_store_credit_conversion(&s.merchant, &s.customer));
    let result = s.refund_client.try_convert_expired_store_credit(&s.merchant, &s.customer);
    assert!(result.is_err());
    assert_eq!(reserve_balance(&s), 500);
}

#[test]
fn test_conversion_rejected_before_expiry() {
    let s = setup();
    fund_reserve(&s, 500);
    issue_voucher(&s);
    s.refund_client
        .set_store_credit_conversion_default(&s.merchant, &true);

    let result = s.refund_client.try_convert_expired_store_credit(&s.merchant, &s.customer);
    assert!(result.is_err());
    assert_eq!(reserve_balance(&s), 500);
    assert_eq!(
        s.refund_client
            .get_store_credit(&s.merchant, &s.customer)
            .credit_amount,
        CREDIT_AMOUNT
    );
}

#[test]
fn test_insufficient_reserve_defers_conversion_and_retries_after_top_up() {
    let s = setup();
    fund_reserve(&s, CREDIT_AMOUNT - 1);
    let expiry = issue_voucher(&s);
    s.refund_client
        .set_store_credit_conversion_default(&s.merchant, &true);
    advance_past(&s, expiry);

    let paid = s
        .refund_client
        .convert_expired_store_credit(&s.merchant, &s.customer);
    assert_eq!(paid, 0);
    assert_eq!(count_events(&s, "store_credit_conversion_deferred"), 1);
    assert_eq!(count_events(&s, "store_credit_converted"), 0);
    assert_eq!(
        s.refund_client
            .get_store_credit(&s.merchant, &s.customer)
            .credit_amount,
        CREDIT_AMOUNT
    );
    assert_eq!(reserve_balance(&s), CREDIT_AMOUNT - 1);

    // Top up the reserve and retry.
    s.token_admin_client.mint(&s.merchant, &1);
    s.token_client.approve(
        &s.merchant,
        &s.refund_client.address,
        &1,
        &(s.env.ledger().sequence() + 1_000),
    );
    s.refund_client.deposit_merchant_reserve(&s.merchant, &1);

    let paid = s
        .refund_client
        .convert_expired_store_credit(&s.merchant, &s.customer);
    assert_eq!(paid, CREDIT_AMOUNT);
    assert_eq!(count_events(&s, "store_credit_converted"), 1);
    assert_eq!(reserve_balance(&s), 0);
}

#[test]
fn test_appeal_locked_reserve_is_not_available_for_conversion() {
    let s = setup();
    fund_reserve(&s, CREDIT_AMOUNT);
    let expiry = issue_voucher(&s);
    s.refund_client
        .set_store_credit_conversion_default(&s.merchant, &true);

    // Lock part of the reserve in the env storage as a pending appeal would.
    s.env.as_contract(&s.refund_client.address, || {
        s.env
            .storage()
            .persistent()
            .set(&DataKey2::MerchantReserveLocked(s.merchant.clone()), &1i128);
    });
    advance_past(&s, expiry);

    let paid = s
        .refund_client
        .convert_expired_store_credit(&s.merchant, &s.customer);
    assert_eq!(paid, 0);
    assert_eq!(count_events(&s, "store_credit_conversion_deferred"), 1);
}

#[test]
fn test_conversion_twice_is_rejected() {
    let s = setup();
    fund_reserve(&s, 500);
    let expiry = issue_voucher(&s);
    s.refund_client
        .set_store_credit_conversion_default(&s.merchant, &true);
    advance_past(&s, expiry);

    s.refund_client
        .convert_expired_store_credit(&s.merchant, &s.customer);
    let result = s.refund_client.try_convert_expired_store_credit(&s.merchant, &s.customer);
    assert!(result.is_err());
    assert_eq!(reserve_balance(&s), 500 - CREDIT_AMOUNT);
}

#[test]
fn test_converted_credit_cannot_be_applied() {
    let s = setup();
    fund_reserve(&s, 500);
    let expiry = issue_voucher(&s);
    s.refund_client
        .set_store_credit_conversion_default(&s.merchant, &true);
    advance_past(&s, expiry);

    s.refund_client
        .convert_expired_store_credit(&s.merchant, &s.customer);
    let result = s
        .refund_client
        .try_apply_store_credit(&s.customer, &s.merchant, &7u32, &1i128);
    assert!(result.is_err());
}

#[test]
fn test_set_conversion_requires_existing_voucher() {
    let s = setup();
    let result = s
        .refund_client
        .try_set_store_credit_conversion(&s.merchant, &s.customer, &true);
    assert!(result.is_err());
}
