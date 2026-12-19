#![cfg(test)]
use crate::{AhjoorEscrowContract, AhjoorEscrowContractClient, EscrowCreateRequest};
use soroban_sdk::{testutils::Address as _, token, Address, BytesN, Env, String};

/// #1259: Creates a disputed escrow and returns (env, client, buyer, seller, arbiter, escrow_id).
fn setup_disputed<'a>() -> (
    Env,
    AhjoorEscrowContractClient<'a>,
    Address,
    Address,
    Address,
    u32,
) {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set_timestamp(1_000);

    let admin = Address::generate(&env);
    let buyer = Address::generate(&env);
    let seller = Address::generate(&env);
    let arbiter = Address::generate(&env);

    let contract_id = env.register_contract(None, AhjoorEscrowContract);
    let client = AhjoorEscrowContractClient::new(&env, &contract_id);
    client.initialize(&admin);

    let token_admin = Address::generate(&env);
    let token_contract = env.register_stellar_asset_contract(token_admin.clone());
    let token_admin_client = token::StellarAssetClient::new(&env, &token_contract);
    token_admin_client.mint(&buyer, &10_000);

    let escrow_id = client.create_escrow_v2(
        &buyer,
        &EscrowCreateRequest {
            seller: seller.clone(),
            arbiter: arbiter.clone(),
            amount: 1000,
            token: token_contract.clone(),
            deadline: env.ledger().timestamp() + 10_000,
            metadata_hash: None,
            sellers: soroban_sdk::vec![&env, (seller.clone(), 10_000u32)],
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
        },
    );
    client.dispute_escrow(&buyer, &escrow_id, &String::from_str(&env, "Issue"), &1000);

    (env, client, buyer, seller, arbiter, escrow_id)
}

fn hash(env: &Env, byte: u8) -> BytesN<32> {
    BytesN::from_array(env, &[byte; 32])
}

#[test]
fn test_arbiter_requests_evidence_from_buyer() {
    let (_env, client, buyer, _seller, arbiter, escrow_id) = setup_disputed();

    client.request_evidence(&arbiter, &escrow_id, &buyer, &3_600);

    let req = client.get_evidence_request(&escrow_id).unwrap();
    assert_eq!(req.request_id, 1);
    assert_eq!(req.requested_by, arbiter);
    assert_eq!(req.requested_party, buyer);
    assert_eq!(req.requested_at, 1_000);
    assert_eq!(req.response_deadline, 1_000 + 3_600);
    assert_eq!(req.response_hash, None);
    assert_eq!(req.responded_at, None);
    assert!(!req.expired);
}

#[test]
fn test_requested_party_responds_with_hash_before_deadline() {
    let (env, client, _buyer, seller, arbiter, escrow_id) = setup_disputed();
    client.request_evidence(&arbiter, &escrow_id, &seller, &3_600);

    env.ledger().set_timestamp(2_000);
    let evidence = hash(&env, 7);
    client.respond_evidence_request(&seller, &escrow_id, &evidence);

    let req = client.get_evidence_request(&escrow_id).unwrap();
    assert_eq!(req.response_hash, Some(evidence));
    assert_eq!(req.responded_at, Some(2_000));
    assert!(!req.expired);
}

#[test]
fn test_response_on_deadline_is_accepted() {
    let (env, client, buyer, _seller, arbiter, escrow_id) = setup_disputed();
    client.request_evidence(&arbiter, &escrow_id, &buyer, &100);

    env.ledger().set_timestamp(1_100);
    client.respond_evidence_request(&buyer, &escrow_id, &hash(&env, 1));
    assert!(client.get_evidence_request(&escrow_id).unwrap().response_hash.is_some());
}

#[test]
#[should_panic(expected = "Error(Contract, #1)")]
fn test_non_arbiter_cannot_request_evidence() {
    let (env, client, buyer, _seller, _arbiter, escrow_id) = setup_disputed();
    let intruder = Address::generate(&env);
    client.request_evidence(&intruder, &escrow_id, &buyer, &3_600);
}

#[test]
#[should_panic(expected = "Error(Contract, #3)")]
fn test_request_for_non_party_rejected() {
    let (env, client, _buyer, _seller, arbiter, escrow_id) = setup_disputed();
    let stranger = Address::generate(&env);
    client.request_evidence(&arbiter, &escrow_id, &stranger, &3_600);
}

#[test]
#[should_panic(expected = "Error(Contract, #4)")]
fn test_zero_response_window_rejected() {
    let (_env, client, buyer, _seller, arbiter, escrow_id) = setup_disputed();
    client.request_evidence(&arbiter, &escrow_id, &buyer, &0);
}

#[test]
#[should_panic(expected = "Error(Contract, #2)")]
fn test_request_on_non_disputed_escrow_rejected() {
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
    let token_contract = env.register_stellar_asset_contract(token_admin.clone());
    token::StellarAssetClient::new(&env, &token_contract).mint(&buyer, &10_000);
    let escrow_id = client.create_escrow_v2(
        &buyer,
        &EscrowCreateRequest {
            seller: seller.clone(),
            arbiter: arbiter.clone(),
            amount: 1000,
            token: token_contract.clone(),
            deadline: env.ledger().timestamp() + 10_000,
            metadata_hash: None,
            sellers: soroban_sdk::vec![&env, (seller.clone(), 10_000u32)],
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
        },
    );
    client.request_evidence(&arbiter, &escrow_id, &buyer, &3_600);
}

#[test]
#[should_panic(expected = "Error(Contract, #5)")]
fn test_second_open_request_rejected() {
    let (_env, client, buyer, seller, arbiter, escrow_id) = setup_disputed();
    client.request_evidence(&arbiter, &escrow_id, &buyer, &3_600);
    client.request_evidence(&arbiter, &escrow_id, &seller, &3_600);
}

#[test]
#[should_panic(expected = "Error(Contract, #7)")]
fn test_other_party_cannot_respond() {
    let (env, client, buyer, _seller, arbiter, escrow_id) = setup_disputed();
    client.request_evidence(&arbiter, &escrow_id, &buyer, &3_600);
    client.respond_evidence_request(&arbiter, &escrow_id, &hash(&env, 1));
}

#[test]
#[should_panic(expected = "Error(Contract, #8)")]
fn test_response_after_deadline_rejected() {
    let (env, client, buyer, _seller, arbiter, escrow_id) = setup_disputed();
    client.request_evidence(&arbiter, &escrow_id, &buyer, &100);
    env.ledger().set_timestamp(1_101);
    client.respond_evidence_request(&buyer, &escrow_id, &hash(&env, 1));
}

#[test]
#[should_panic(expected = "Error(Contract, #6)")]
fn test_second_response_rejected() {
    let (env, client, buyer, _seller, arbiter, escrow_id) = setup_disputed();
    client.request_evidence(&arbiter, &escrow_id, &buyer, &3_600);
    client.respond_evidence_request(&buyer, &escrow_id, &hash(&env, 1));
    client.respond_evidence_request(&buyer, &escrow_id, &hash(&env, 2));
}

#[test]
fn test_expiry_is_recorded_after_deadline() {
    let (env, client, buyer, _seller, arbiter, escrow_id) = setup_disputed();
    client.request_evidence(&arbiter, &escrow_id, &buyer, &100);

    env.ledger().set_timestamp(1_101);
    client.expire_evidence_request(&escrow_id);

    let req = client.get_evidence_request(&escrow_id).unwrap();
    assert!(req.expired);
    assert_eq!(req.response_hash, None);
}

#[test]
#[should_panic(expected = "Error(Contract, #9)")]
fn test_expiry_before_deadline_rejected() {
    let (env, client, buyer, _seller, arbiter, escrow_id) = setup_disputed();
    client.request_evidence(&arbiter, &escrow_id, &buyer, &100);
    env.ledger().set_timestamp(1_100);
    client.expire_evidence_request(&escrow_id);
}

#[test]
#[should_panic(expected = "Error(Contract, #6)")]
fn test_expired_request_cannot_be_answered() {
    let (env, client, buyer, _seller, arbiter, escrow_id) = setup_disputed();
    client.request_evidence(&arbiter, &escrow_id, &buyer, &100);
    env.ledger().set_timestamp(1_200);
    client.expire_evidence_request(&escrow_id);
    client.respond_evidence_request(&buyer, &escrow_id, &hash(&env, 1));
}

#[test]
fn test_new_request_allowed_after_expiry() {
    let (env, client, buyer, seller, arbiter, escrow_id) = setup_disputed();
    client.request_evidence(&arbiter, &escrow_id, &buyer, &100);
    env.ledger().set_timestamp(1_200);
    client.expire_evidence_request(&escrow_id);

    client.request_evidence(&arbiter, &escrow_id, &seller, &3_600);
    let req = client.get_evidence_request(&escrow_id).unwrap();
    assert_eq!(req.request_id, 2);
    assert_eq!(req.requested_party, seller);
    assert!(!req.expired);
}

#[test]
fn test_get_evidence_request_none_when_never_requested() {
    let (_env, client, _buyer, _seller, _arbiter, escrow_id) = setup_disputed();
    assert_eq!(client.get_evidence_request(&escrow_id), None);
}
