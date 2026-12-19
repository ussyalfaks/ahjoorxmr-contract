#![cfg(test)]
use crate::{AhjoorEscrowContract, AhjoorEscrowContractClient, EscrowCreateRequest, EscrowStatus};
use soroban_sdk::{testutils::Address as _, token, Address, BytesN, Env, String};

const AMOUNT: i128 = 1_000;
const ADVANCE_BPS: u32 = 2_000; // 20%
const ADVANCE: i128 = 200;

struct Setup<'a> {
    env: Env,
    client: AhjoorEscrowContractClient<'a>,
    admin: Address,
    buyer: Address,
    seller: Address,
    arbiter: Address,
    token: Address,
    token_client: token::Client<'a>,
}

fn setup<'a>() -> Setup<'a> {
    let env = Env::default();
    env.mock_all_auths();

    let admin = Address::generate(&env);
    let buyer = Address::generate(&env);
    let seller = Address::generate(&env);
    let arbiter = Address::generate(&env);

    let contract_id = env.register_contract(None, AhjoorEscrowContract);
    let client = AhjoorEscrowContractClient::new(&env, &contract_id);
    client.initialize(&admin);

    let token_admin = Address::generate(&env);
    let token = env.register_stellar_asset_contract(token_admin.clone());
    let token_client = token::Client::new(&env, &token);
    token::StellarAssetClient::new(&env, &token).mint(&buyer, &AMOUNT);

    Setup {
        env,
        client,
        admin,
        buyer,
        seller,
        arbiter,
        token,
        token_client,
    }
}

fn request(s: &Setup) -> EscrowCreateRequest {
    EscrowCreateRequest {
        seller: s.seller.clone(),
        arbiter: s.arbiter.clone(),
        amount: AMOUNT,
        token: s.token.clone(),
        deadline: s.env.ledger().timestamp() + 1_000,
        metadata_hash: None,
        sellers: soroban_sdk::vec![&s.env, (s.seller.clone(), 10_000u32)],
        auto_renew: false,
        renewal_count: 0,
        buyer_inactivity_secs: 0,
        min_lock_until: None,
        release_base: None,
        release_quote: None,
        release_comparison: None,
        release_threshold_price: None,
        arbiter_fee_bps: None,
        dispute_default_winner: None,
        auto_renew_max_renewals: None,
        auto_renew_interval_ledgers: None,
    }
}

fn create_with_advance(s: &Setup, advance_bps: u32) -> u32 {
    s.client
        .create_escrow_with_advance(&s.buyer, &request(s), &advance_bps)
}

fn hash(s: &Setup) -> BytesN<32> {
    BytesN::from_array(&s.env, &[7u8; 32])
}

#[test]
fn test_accept_releases_advance_and_release_pays_remainder() {
    let s = setup();
    let id = create_with_advance(&s, ADVANCE_BPS);
    assert_eq!(s.token_client.balance(&s.seller), 0);

    s.client.accept_escrow(&s.seller, &id);

    assert_eq!(s.token_client.balance(&s.seller), ADVANCE);
    assert_eq!(s.token_client.balance(&s.client.address), AMOUNT - ADVANCE);
    let escrow = s.client.get_escrow(&id);
    assert_eq!(escrow.amount, AMOUNT - ADVANCE);
    assert_eq!(escrow.status, EscrowStatus::Active);

    s.client.release_escrow(&s.buyer, &id);

    assert_eq!(s.token_client.balance(&s.seller), AMOUNT);
    assert_eq!(s.token_client.balance(&s.client.address), 0);
}

#[test]
fn test_no_advance_when_bps_is_zero() {
    let s = setup();
    let id = create_with_advance(&s, 0);
    let result = s.client.try_accept_escrow(&s.seller, &id);
    assert!(result.is_err());
    assert_eq!(s.client.get_escrow(&id).amount, AMOUNT);
}

#[test]
#[should_panic]
fn test_advance_cannot_exceed_admin_max() {
    let s = setup();
    s.client.set_max_advance_bps(&s.admin, &1_000);
    assert_eq!(s.client.get_max_advance_bps(), 1_000);
    create_with_advance(&s, 1_001);
}

#[test]
fn test_advance_within_admin_max_is_accepted() {
    let s = setup();
    s.client.set_max_advance_bps(&s.admin, &1_000);
    let id = create_with_advance(&s, 1_000);
    s.client.accept_escrow(&s.seller, &id);
    assert_eq!(s.token_client.balance(&s.seller), 100);
}

#[test]
fn test_only_seller_can_accept_and_only_once() {
    let s = setup();
    let id = create_with_advance(&s, ADVANCE_BPS);

    let stranger = Address::generate(&s.env);
    assert!(s.client.try_accept_escrow(&stranger, &id).is_err());
    assert!(s.client.try_accept_escrow(&s.buyer, &id).is_err());

    s.client.accept_escrow(&s.seller, &id);
    assert!(s.client.try_accept_escrow(&s.seller, &id).is_err());
    assert_eq!(s.token_client.balance(&s.seller), ADVANCE);
}

#[test]
fn test_refund_after_advance_returns_only_remaining_balance() {
    let s = setup();
    let id = create_with_advance(&s, ADVANCE_BPS);
    s.client.accept_escrow(&s.seller, &id);

    let reason = hash(&s);
    s.client.request_cancellation(&s.buyer, &id, &reason);
    s.client.accept_cancellation(&s.seller, &id);

    // Buyer is refunded the remaining 800; the 200 advance stays with the seller.
    assert_eq!(s.token_client.balance(&s.buyer), AMOUNT - ADVANCE);
    assert_eq!(s.token_client.balance(&s.seller), ADVANCE);
    assert_eq!(s.token_client.balance(&s.client.address), 0);
}

#[test]
fn test_dispute_split_applies_to_remaining_balance_after_advance() {
    let s = setup();
    let id = create_with_advance(&s, ADVANCE_BPS);
    s.client.accept_escrow(&s.seller, &id);

    let reason = String::from_str(&s.env, "quality");
    s.client
        .dispute_escrow(&s.buyer, &id, &reason, &(AMOUNT - ADVANCE));
    // Buyer wins 50% of the remaining 800.
    s.client.resolve_dispute(&s.arbiter, &id, &50, &hash(&s));

    assert_eq!(s.token_client.balance(&s.buyer), 400);
    // Seller: advance 200 + remaining share 400.
    assert_eq!(s.token_client.balance(&s.seller), ADVANCE + 400);
    assert_eq!(s.token_client.balance(&s.client.address), 0);
}

#[test]
fn test_dispute_before_acceptance_has_no_advance_paid() {
    let s = setup();
    let id = create_with_advance(&s, ADVANCE_BPS);

    let reason = String::from_str(&s.env, "not started");
    s.client.dispute_escrow(&s.buyer, &id, &reason, &AMOUNT);
    s.client.resolve_dispute(&s.arbiter, &id, &100, &hash(&s));

    assert_eq!(s.token_client.balance(&s.buyer), AMOUNT);
    assert_eq!(s.token_client.balance(&s.seller), 0);
}
