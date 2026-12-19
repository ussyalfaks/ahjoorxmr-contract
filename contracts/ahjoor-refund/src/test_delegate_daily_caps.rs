#![cfg(test)]
//! #1283: Rolling 24h total approval cap per delegate.
use super::*;
use crate::test_delegate_caps::{request_refund, setup};
use soroban_sdk::testutils::Address as _;
use soroban_sdk::Address;

const DAY: u64 = 86_400;

#[test]
fn test_daily_cap_allowance_decreases_with_approvals() {
    let s = setup();
    let d = Address::generate(&s.env);
    s.refund_client.add_delegate(&s.merchant, &d, &None);
    s.refund_client
        .set_delegate_daily_cap(&s.merchant, &d, &Some(1_000));
    assert_eq!(
        s.refund_client.get_delegate_daily_allowance(&s.merchant, &d),
        Some(1_000)
    );

    let id = request_refund(&s, 300);
    s.refund_client.approve_refund(&d, &id);
    assert_eq!(
        s.refund_client.get_delegate_daily_allowance(&s.merchant, &d),
        Some(700)
    );
}

#[test]
#[should_panic(expected = "Error(Contract, #4009)")]
fn test_approval_beyond_daily_allowance_fails_with_typed_error() {
    let s = setup();
    let d = Address::generate(&s.env);
    s.refund_client.add_delegate(&s.merchant, &d, &None);
    s.refund_client
        .set_delegate_daily_cap(&s.merchant, &d, &Some(500));

    let first = request_refund(&s, 300);
    s.refund_client.approve_refund(&d, &first);

    // 300 already approved in this window; another 300 would total 600 > 500.
    let second = request_refund(&s, 300);
    s.refund_client.approve_refund(&d, &second);
}

#[test]
fn test_approval_within_daily_allowance_succeeds() {
    let s = setup();
    let d = Address::generate(&s.env);
    s.refund_client.add_delegate(&s.merchant, &d, &None);
    s.refund_client
        .set_delegate_daily_cap(&s.merchant, &d, &Some(500));

    let first = request_refund(&s, 300);
    s.refund_client.approve_refund(&d, &first);
    let second = request_refund(&s, 200);
    s.refund_client.approve_refund(&d, &second);

    assert_eq!(
        s.refund_client.get_refund(&second).status,
        RefundStatus::Approved
    );
    assert_eq!(
        s.refund_client.get_delegate_daily_allowance(&s.merchant, &d),
        Some(0)
    );
}

#[test]
fn test_daily_allowance_rolls_off_after_24h() {
    let s = setup();
    s.env.ledger().set_timestamp(1_000);
    let d = Address::generate(&s.env);
    s.refund_client.add_delegate(&s.merchant, &d, &None);
    s.refund_client
        .set_delegate_daily_cap(&s.merchant, &d, &Some(500));

    let first = request_refund(&s, 300);
    s.refund_client.approve_refund(&d, &first); // t = 1_000
    let second = request_refund(&s, 200);
    s.env.ledger().set_timestamp(1_000 + DAY / 2);
    s.refund_client.approve_refund(&d, &second); // t = 1_000 + DAY/2
    assert_eq!(
        s.refund_client.get_delegate_daily_allowance(&s.merchant, &d),
        Some(0)
    );

    // The first approval expires at exactly t + 24h; only the second still counts.
    s.env.ledger().set_timestamp(1_000 + DAY);
    assert_eq!(
        s.refund_client.get_delegate_daily_allowance(&s.merchant, &d),
        Some(300)
    );
    let third = request_refund(&s, 300);
    s.refund_client.approve_refund(&d, &third);
    assert_eq!(
        s.refund_client.get_delegate_daily_allowance(&s.merchant, &d),
        Some(0)
    );
}

#[test]
fn test_approval_still_counts_one_second_before_window_expires() {
    let s = setup();
    s.env.ledger().set_timestamp(1_000);
    let d = Address::generate(&s.env);
    s.refund_client.add_delegate(&s.merchant, &d, &None);
    s.refund_client
        .set_delegate_daily_cap(&s.merchant, &d, &Some(500));

    let first = request_refund(&s, 500);
    s.refund_client.approve_refund(&d, &first);

    s.env.ledger().set_timestamp(1_000 + DAY - 1);
    assert_eq!(
        s.refund_client.get_delegate_daily_allowance(&s.merchant, &d),
        Some(0)
    );
}

#[test]
#[should_panic(expected = "Error(Contract, #4009)")]
fn test_voucher_approval_respects_daily_cap() {
    let s = setup();
    let d = Address::generate(&s.env);
    s.refund_client.add_delegate(&s.merchant, &d, &None);
    s.refund_client
        .set_delegate_daily_cap(&s.merchant, &d, &Some(100));
    let id = request_refund(&s, 300);
    s.refund_client
        .approve_refund_as_voucher(&d, &id, &300i128, &0u64);
}

#[test]
fn test_merchant_approval_ignores_delegate_daily_cap() {
    let s = setup();
    let d = Address::generate(&s.env);
    s.refund_client.add_delegate(&s.merchant, &d, &None);
    s.refund_client
        .set_delegate_daily_cap(&s.merchant, &d, &Some(100));
    let id = request_refund(&s, 300);
    s.refund_client.approve_refund(&s.merchant, &id);
    assert_eq!(
        s.refund_client.get_refund(&id).status,
        RefundStatus::Approved
    );
}

#[test]
fn test_clearing_daily_cap_removes_limit() {
    let s = setup();
    let d = Address::generate(&s.env);
    s.refund_client.add_delegate(&s.merchant, &d, &None);
    s.refund_client
        .set_delegate_daily_cap(&s.merchant, &d, &Some(100));
    assert_eq!(
        s.refund_client.get_delegate_daily_allowance(&s.merchant, &d),
        Some(100)
    );

    s.refund_client.set_delegate_daily_cap(&s.merchant, &d, &None);
    assert_eq!(
        s.refund_client.get_delegate_daily_allowance(&s.merchant, &d),
        None
    );
    let id = request_refund(&s, 300);
    s.refund_client.approve_refund(&d, &id);
    assert_eq!(
        s.refund_client.get_refund(&id).status,
        RefundStatus::Approved
    );
}

#[test]
fn test_remove_delegate_clears_daily_cap_and_history() {
    let s = setup();
    let d = Address::generate(&s.env);
    s.refund_client.add_delegate(&s.merchant, &d, &None);
    s.refund_client
        .set_delegate_daily_cap(&s.merchant, &d, &Some(300));
    let id = request_refund(&s, 300);
    s.refund_client.approve_refund(&d, &id);

    s.refund_client.remove_delegate(&s.merchant, &d);
    s.refund_client.add_delegate(&s.merchant, &d, &None);
    assert_eq!(
        s.refund_client.get_delegate_daily_allowance(&s.merchant, &d),
        None
    );
}

#[test]
#[should_panic(expected = "Address is not a delegate")]
fn test_set_daily_cap_requires_delegate() {
    let s = setup();
    let stranger = Address::generate(&s.env);
    s.refund_client
        .set_delegate_daily_cap(&s.merchant, &stranger, &Some(100));
}

#[test]
#[should_panic(expected = "Delegate daily cap must be positive")]
fn test_set_daily_cap_zero_panics() {
    let s = setup();
    let d = Address::generate(&s.env);
    s.refund_client.add_delegate(&s.merchant, &d, &None);
    s.refund_client
        .set_delegate_daily_cap(&s.merchant, &d, &Some(0));
}
