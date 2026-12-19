#![cfg(test)]
//! #1284: M-of-N multisig approval for refunds above a merchant threshold.
use super::test_delegate_caps::{request_refund, setup, Setup};
use super::*;
use soroban_sdk::{vec, Address, Vec};

const WINDOW: u64 = 1_000;
const DISPUTE_WINDOW: u64 = 86_400;

fn set_policy(s: &Setup, approvers: Vec<Address>, threshold: u32, change: Vec<Address>) {
    s.refund_client.set_refund_multisig_policy(
        &s.merchant,
        &200,
        &approvers,
        &threshold,
        &WINDOW,
        &change,
    );
}

fn status(s: &Setup, id: u32) -> RefundStatus {
    s.refund_client.get_refund(&id).status
}

#[test]
fn test_policy_set_and_get() {
    let s = setup();
    let other = Address::generate(&s.env);
    set_policy(
        &s,
        vec![&s.env, s.merchant.clone(), other.clone()],
        2,
        Vec::new(&s.env),
    );
    let policy = s.refund_client.get_refund_multisig_policy(&s.merchant).unwrap();
    assert_eq!(policy.amount_threshold, 200);
    assert_eq!(policy.threshold, 2);
    assert_eq!(policy.approval_window_seconds, WINDOW);
    assert_eq!(policy.approvers.len(), 2);
}

#[test]
#[should_panic(expected = "InvalidRefundMultisigPolicy")]
fn test_threshold_above_approver_count_rejected() {
    let s = setup();
    set_policy(&s, vec![&s.env, s.merchant.clone()], 2, Vec::new(&s.env));
}

#[test]
fn test_above_threshold_refund_pending_until_quorum() {
    let s = setup();
    let d = Address::generate(&s.env);
    s.refund_client.add_delegate(&s.merchant, &d, &None);
    set_policy(
        &s,
        vec![&s.env, s.merchant.clone(), d.clone()],
        2,
        Vec::new(&s.env),
    );
    let id = request_refund(&s, 300);

    s.refund_client.approve_refund(&s.merchant, &id);
    assert_eq!(status(&s, id), RefundStatus::Requested);
    assert_eq!(s.refund_client.get_refund_approvals(&id).unwrap().len(), 1);

    s.refund_client.approve_refund(&d, &id);
    assert_eq!(status(&s, id), RefundStatus::Approved);
    assert!(s.refund_client.get_refund_approvals(&id).is_none());
}

#[test]
#[should_panic(expected = "RefundAlreadyApproved")]
fn test_same_approver_cannot_approve_twice() {
    let s = setup();
    set_policy(&s, vec![&s.env, s.merchant.clone()], 2, Vec::new(&s.env));
    let id = request_refund(&s, 300);
    s.refund_client.approve_refund(&s.merchant, &id);
    s.refund_client.approve_refund(&s.merchant, &id);
}

#[test]
#[should_panic(expected = "NotARefundApprover")]
fn test_delegate_outside_approver_set_cannot_approve() {
    let s = setup();
    let d = Address::generate(&s.env);
    s.refund_client.add_delegate(&s.merchant, &d, &None);
    set_policy(
        &s,
        vec![&s.env, s.merchant.clone(), Address::generate(&s.env)],
        2,
        Vec::new(&s.env),
    );
    let id = request_refund(&s, 300);
    s.refund_client.approve_refund(&d, &id);
}

#[test]
fn test_refund_at_threshold_is_not_gated() {
    let s = setup();
    set_policy(
        &s,
        vec![&s.env, s.merchant.clone(), Address::generate(&s.env)],
        2,
        Vec::new(&s.env),
    );
    let id = request_refund(&s, 200);
    s.refund_client.approve_refund(&s.merchant, &id);
    assert_eq!(status(&s, id), RefundStatus::Approved);
}

#[test]
fn test_admin_approval_bypasses_multisig() {
    let s = setup();
    set_policy(
        &s,
        vec![&s.env, s.merchant.clone(), Address::generate(&s.env)],
        2,
        Vec::new(&s.env),
    );
    let id = request_refund(&s, 300);
    s.refund_client.approve_refund(&s.admin, &id);
    assert_eq!(status(&s, id), RefundStatus::Approved);
}

#[test]
fn test_approvals_expire_after_window() {
    let s = setup();
    let d = Address::generate(&s.env);
    s.refund_client.add_delegate(&s.merchant, &d, &None);
    set_policy(
        &s,
        vec![&s.env, s.merchant.clone(), d.clone()],
        2,
        Vec::new(&s.env),
    );
    let id = request_refund(&s, 300);
    s.refund_client.approve_refund(&s.merchant, &id);

    s.env.ledger().with_mut(|l| l.timestamp += WINDOW);
    assert!(s.refund_client.get_refund_approvals(&id).is_none());

    // The expired round is discarded: the delegate starts a fresh round alone.
    s.refund_client.approve_refund(&d, &id);
    assert_eq!(status(&s, id), RefundStatus::Requested);
    assert_eq!(s.refund_client.get_refund_approvals(&id).unwrap().len(), 1);

    s.refund_client.approve_refund(&s.merchant, &id);
    assert_eq!(status(&s, id), RefundStatus::Approved);
}

#[test]
#[should_panic(expected = "RequiresMultisigApproval")]
fn test_auto_approval_cannot_bypass_threshold() {
    let s = setup();
    set_policy(
        &s,
        vec![&s.env, s.merchant.clone(), Address::generate(&s.env)],
        2,
        Vec::new(&s.env),
    );
    let id = request_refund(&s, 300);
    s.env
        .ledger()
        .with_mut(|l| l.timestamp += DISPUTE_WINDOW + 1);
    s.refund_client.auto_approve_refund(&id);
}

#[test]
#[should_panic(expected = "RequiresMultisigApproval")]
fn test_merchant_refund_cannot_bypass_threshold() {
    let s = setup();
    set_policy(
        &s,
        vec![&s.env, s.merchant.clone(), Address::generate(&s.env)],
        2,
        Vec::new(&s.env),
    );
    s.refund_client.merchant_refund(&s.merchant, &0u32, &300, &4u32);
}

#[test]
#[should_panic(expected = "InsufficientRefundApprovals")]
fn test_policy_change_needs_current_quorum() {
    let s = setup();
    set_policy(
        &s,
        vec![&s.env, s.merchant.clone(), Address::generate(&s.env)],
        2,
        Vec::new(&s.env),
    );
    set_policy(&s, vec![&s.env, s.merchant.clone()], 1, Vec::new(&s.env));
}

#[test]
fn test_policy_change_with_current_quorum() {
    let s = setup();
    let other = Address::generate(&s.env);
    let approvers = vec![&s.env, s.merchant.clone(), other.clone()];
    set_policy(&s, approvers.clone(), 2, Vec::new(&s.env));
    set_policy(&s, approvers.clone(), 1, approvers);
    let policy = s.refund_client.get_refund_multisig_policy(&s.merchant).unwrap();
    assert_eq!(policy.threshold, 1);
}

#[test]
fn test_remove_policy_restores_single_approval() {
    let s = setup();
    let other = Address::generate(&s.env);
    let approvers = vec![&s.env, s.merchant.clone(), other];
    set_policy(&s, approvers.clone(), 2, Vec::new(&s.env));
    s.refund_client
        .remove_refund_multisig_policy(&s.merchant, &approvers);
    assert!(s.refund_client.get_refund_multisig_policy(&s.merchant).is_none());

    let id = request_refund(&s, 300);
    s.refund_client.approve_refund(&s.merchant, &id);
    assert_eq!(status(&s, id), RefundStatus::Approved);
}
