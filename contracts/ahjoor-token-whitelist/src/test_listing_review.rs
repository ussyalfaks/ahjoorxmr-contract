#![cfg(test)]
//! #1302: Listing expiry requiring periodic re-approval.
extern crate std;

use soroban_sdk::{
    testutils::{Address as _, Ledger},
    Address, Env, Vec,
};

use crate::{ListingReview, TokenWhitelistContract, TokenWhitelistContractClient, WhitelistAction};

const START: u32 = 1_000;
const PERIOD: u32 = 500;

struct Setup {
    env: Env,
    client: TokenWhitelistContractClient<'static>,
    admin: Address,
    token: Address,
}

fn setup() -> Setup {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set_sequence_number(START);
    let id = env.register(TokenWhitelistContract, ());
    let client = TokenWhitelistContractClient::new(&env, &id);
    let admin = Address::generate(&env);
    client.initialize(&admin);
    let token = Address::generate(&env);
    client.add_token(&admin, &token);
    Setup { env, client, admin, token }
}

fn add_token(s: &Setup) -> Address {
    let token = Address::generate(&s.env);
    s.client.add_token(&s.admin, &token);
    token
}

fn set_ledger(s: &Setup, ledger: u32) {
    s.env.ledger().set_sequence_number(ledger);
}

fn sorted(tokens: Vec<Address>) -> std::vec::Vec<Address> {
    let mut v: std::vec::Vec<Address> = tokens.iter().collect();
    v.sort();
    v
}

// ── Review period lifecycle ─────────────────────────────────────────────────

#[test]
fn test_no_review_period_never_expires() {
    let s = setup();
    set_ledger(&s, START + 10_000_000);
    assert_eq!(s.client.get_listing_review(&s.token), None);
    assert!(!s.client.is_listing_expired(&s.token));
    assert!(s.client.is_token_allowed_for_new(&s.token));
}

#[test]
fn test_set_review_period_records_schedule() {
    let s = setup();
    s.client.set_review_period(&s.admin, &s.token, &PERIOD);
    assert_eq!(
        s.client.get_listing_review(&s.token),
        Some(ListingReview {
            review_period_ledgers: PERIOD,
            last_approved_ledger: START,
            review_due_ledger: START + PERIOD,
        })
    );
}

#[test]
fn test_listing_usable_until_due_ledger() {
    let s = setup();
    s.client.set_review_period(&s.admin, &s.token, &PERIOD);
    set_ledger(&s, START + PERIOD - 1);
    assert!(!s.client.is_listing_expired(&s.token));
    assert!(s.client.is_token_allowed_for_new(&s.token));
    assert!(s.client.is_token_usable(&s.token));
}

#[test]
fn test_expired_listing_only_serves_existing_positions() {
    let s = setup();
    s.client.set_review_period(&s.admin, &s.token, &PERIOD);
    set_ledger(&s, START + PERIOD);

    assert!(s.client.is_listing_expired(&s.token));
    // New positions are rejected...
    assert!(!s.client.is_token_allowed_for_new(&s.token));
    assert!(!s.client.is_token_usable(&s.token));
    // ...existing ones keep working, and the token stays listed.
    assert!(s.client.is_token_allowed(&s.token));
    assert!(s.client.is_whitelisted(&s.token));
}

#[test]
fn test_reapprove_restores_and_restarts_period() {
    let s = setup();
    s.client.set_review_period(&s.admin, &s.token, &PERIOD);
    let now = START + PERIOD + 10;
    set_ledger(&s, now);
    assert!(s.client.is_listing_expired(&s.token));

    s.client.reapprove_token(&s.admin, &s.token);

    assert!(!s.client.is_listing_expired(&s.token));
    assert!(s.client.is_token_allowed_for_new(&s.token));
    let review = s.client.get_listing_review(&s.token).unwrap();
    assert_eq!(review.last_approved_ledger, now);
    assert_eq!(review.review_due_ledger, now + PERIOD);

    let log = s.client.get_change_log(&0, &50);
    let last = log.get(log.len() - 1).unwrap();
    assert_eq!(last.action, WhitelistAction::Reapproved);
    assert_eq!(last.actor, s.admin);
}

#[test]
fn test_reapprove_before_expiry_extends_due_ledger() {
    let s = setup();
    s.client.set_review_period(&s.admin, &s.token, &PERIOD);
    set_ledger(&s, START + 100);
    s.client.reapprove_token(&s.admin, &s.token);
    assert_eq!(
        s.client.get_listing_review(&s.token).unwrap().review_due_ledger,
        START + 100 + PERIOD
    );
}

#[test]
fn test_changing_period_keeps_last_approval() {
    let s = setup();
    s.client.set_review_period(&s.admin, &s.token, &PERIOD);
    set_ledger(&s, START + 200);
    s.client.set_review_period(&s.admin, &s.token, &100);

    let review = s.client.get_listing_review(&s.token).unwrap();
    assert_eq!(review.last_approved_ledger, START);
    assert_eq!(review.review_due_ledger, START + 100);
    assert!(s.client.is_listing_expired(&s.token));
}

#[test]
fn test_clear_review_period_removes_expiry() {
    let s = setup();
    s.client.set_review_period(&s.admin, &s.token, &PERIOD);
    set_ledger(&s, START + PERIOD);
    assert!(s.client.is_listing_expired(&s.token));

    s.client.clear_review_period(&s.admin, &s.token);

    assert_eq!(s.client.get_listing_review(&s.token), None);
    assert!(!s.client.is_listing_expired(&s.token));
    assert!(s.client.is_token_allowed_for_new(&s.token));
    assert_eq!(s.client.get_tokens_due_for_review(&0, &0, &50).len(), 0);
}

#[test]
fn test_remove_token_clears_review() {
    let s = setup();
    s.client.set_review_period(&s.admin, &s.token, &PERIOD);
    s.client.remove_token(&s.admin, &s.token);
    assert_eq!(s.client.get_listing_review(&s.token), None);
    set_ledger(&s, START + PERIOD);
    assert_eq!(s.client.get_tokens_due_for_review(&0, &0, &50).len(), 0);

    // Re-listing starts without a review requirement.
    s.client.add_token(&s.admin, &s.token);
    assert!(s.client.is_token_allowed_for_new(&s.token));
}

// ── Due-for-review view ─────────────────────────────────────────────────────

#[test]
fn test_get_tokens_due_for_review_filters_by_horizon() {
    let s = setup();
    let t2 = add_token(&s);
    let t3 = add_token(&s);
    let _unreviewed = add_token(&s);
    s.client.set_review_period(&s.admin, &s.token, &100); // due START+100
    s.client.set_review_period(&s.admin, &t2, &200); // due START+200
    s.client.set_review_period(&s.admin, &t3, &300); // due START+300

    set_ledger(&s, START + 150);
    // Already expired.
    assert_eq!(
        sorted(s.client.get_tokens_due_for_review(&0, &0, &50)),
        std::vec![s.token.clone()]
    );
    // Due within the next 50 ledgers.
    let mut expected = std::vec![s.token.clone(), t2.clone()];
    expected.sort();
    assert_eq!(sorted(s.client.get_tokens_due_for_review(&50, &0, &50)), expected);
    // Everything with a review period.
    assert_eq!(s.client.get_tokens_due_for_review(&1_000, &0, &50).len(), 3);
}

#[test]
fn test_get_tokens_due_for_review_paginates_matches() {
    let s = setup();
    let mut tokens = std::vec![s.token.clone()];
    for _ in 0..4 {
        tokens.push(add_token(&s));
    }
    for t in tokens.iter() {
        s.client.set_review_period(&s.admin, t, &PERIOD);
    }
    // Not due: excluded from every page.
    let fresh = add_token(&s);
    set_ledger(&s, START + PERIOD);
    s.client.set_review_period(&s.admin, &fresh, &PERIOD);

    let p1 = s.client.get_tokens_due_for_review(&0, &0, &2);
    let p2 = s.client.get_tokens_due_for_review(&0, &2, &2);
    let p3 = s.client.get_tokens_due_for_review(&0, &4, &2);
    let p4 = s.client.get_tokens_due_for_review(&0, &6, &2);
    assert_eq!((p1.len(), p2.len(), p3.len(), p4.len()), (2, 2, 1, 0));

    let mut all: std::vec::Vec<Address> = p1.iter().chain(p2.iter()).chain(p3.iter()).collect();
    all.sort();
    tokens.sort();
    assert_eq!(all, tokens);
    assert!(!all.contains(&fresh));
}

#[test]
fn test_reapproved_token_leaves_due_list() {
    let s = setup();
    s.client.set_review_period(&s.admin, &s.token, &PERIOD);
    set_ledger(&s, START + PERIOD);
    assert_eq!(s.client.get_tokens_due_for_review(&0, &0, &50).len(), 1);
    s.client.reapprove_token(&s.admin, &s.token);
    assert_eq!(s.client.get_tokens_due_for_review(&0, &0, &50).len(), 0);
}

// ── Error branches ──────────────────────────────────────────────────────────

#[test]
#[should_panic(expected = "Error(Contract, #26)")]
fn test_zero_review_period_rejected() {
    let s = setup();
    s.client.set_review_period(&s.admin, &s.token, &0);
}

#[test]
#[should_panic(expected = "Error(Contract, #26)")]
fn test_review_period_overflow_rejected() {
    let s = setup();
    s.client.set_review_period(&s.admin, &s.token, &u32::MAX);
}

#[test]
#[should_panic(expected = "Error(Contract, #27)")]
fn test_reapprove_without_review_period_rejected() {
    let s = setup();
    s.client.reapprove_token(&s.admin, &s.token);
}

#[test]
#[should_panic(expected = "Error(Contract, #27)")]
fn test_clear_without_review_period_rejected() {
    let s = setup();
    s.client.clear_review_period(&s.admin, &s.token);
}

#[test]
#[should_panic(expected = "Token not whitelisted")]
fn test_set_review_period_unlisted_token_rejected() {
    let s = setup();
    s.client.set_review_period(&s.admin, &Address::generate(&s.env), &PERIOD);
}

#[test]
#[should_panic(expected = "Unauthorized: caller is not admin")]
fn test_set_review_period_non_admin_rejected() {
    let s = setup();
    s.client.set_review_period(&Address::generate(&s.env), &s.token, &PERIOD);
}

#[test]
#[should_panic(expected = "Unauthorized: caller is not admin")]
fn test_reapprove_non_admin_rejected() {
    let s = setup();
    s.client.set_review_period(&s.admin, &s.token, &PERIOD);
    s.client.reapprove_token(&Address::generate(&s.env), &s.token);
}
