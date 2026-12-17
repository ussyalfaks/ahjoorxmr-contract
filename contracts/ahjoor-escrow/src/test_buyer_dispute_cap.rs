#![cfg(test)]

use crate::{AhjoorEscrowContract, AhjoorEscrowContractClient, EscrowErrorExt5};
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token::StellarAssetClient as TokenAdminClient,
    Address, BytesN, Env, String, Vec,
};

type Setup = (
    Env,
    Address,
    Address,
    Address,
    Address,
    AhjoorEscrowContractClient<'static>,
    Address,
);

fn setup() -> Setup {
    let env = Env::default();
    env.mock_all_auths();

    let admin = Address::generate(&env);
    let buyer = Address::generate(&env);
    let seller = Address::generate(&env);
    let arbiter = Address::generate(&env);

    let token_admin = Address::generate(&env);
    let token_addr = env
        .register_stellar_asset_contract_v2(token_admin.clone())
        .address();
    TokenAdminClient::new(&env, &token_addr).mint(&buyer, &100_000);

    let contract_id = env.register(AhjoorEscrowContract, ());
    let client = AhjoorEscrowContractClient::new(&env, &contract_id);
    client.initialize(&admin);
    client.add_allowed_token(&admin, &token_addr);

    (env, admin, buyer, seller, arbiter, client, token_addr)
}

fn open_escrow(
    env: &Env,
    client: &AhjoorEscrowContractClient,
    buyer: &Address,
    seller: &Address,
    arbiter: &Address,
    token: &Address,
) -> u32 {
    client.create_escrow(
        buyer,
        seller,
        arbiter,
        &1000,
        token,
        &(env.ledger().timestamp() + 86400),
        &None,
        &Vec::new(env),
        &false,
        &0,
    )
}

fn dispute(env: &Env, client: &AhjoorEscrowContractClient, buyer: &Address, escrow_id: u32) {
    client.dispute_escrow(buyer, &escrow_id, &String::from_str(env, "issue"), &1000);
}

#[test]
fn test_cap_defaults_to_unlimited() {
    let (env, _admin, buyer, seller, arbiter, client, token) = setup();

    assert_eq!(client.get_max_open_disputes_per_buyer(), 0);

    for _ in 0..3 {
        let escrow_id = open_escrow(&env, &client, &buyer, &seller, &arbiter, &token);
        dispute(&env, &client, &buyer, escrow_id);
    }
    assert_eq!(client.get_buyer_open_dispute_count(&buyer), 3);
}

#[test]
fn test_dispute_rejected_once_buyer_cap_reached() {
    let (env, admin, buyer, seller, arbiter, client, token) = setup();

    client.set_max_open_disputes_per_buyer(&admin, &2);
    assert_eq!(client.get_max_open_disputes_per_buyer(), 2);

    let e1 = open_escrow(&env, &client, &buyer, &seller, &arbiter, &token);
    let e2 = open_escrow(&env, &client, &buyer, &seller, &arbiter, &token);
    let e3 = open_escrow(&env, &client, &buyer, &seller, &arbiter, &token);
    dispute(&env, &client, &buyer, e1);
    dispute(&env, &client, &buyer, e2);
    assert_eq!(client.get_buyer_open_dispute_count(&buyer), 2);

    let result = client.try_dispute_escrow(&buyer, &e3, &String::from_str(&env, "issue"), &1000);
    assert_eq!(
        result.unwrap_err().unwrap(),
        EscrowErrorExt5::MaxOpenDisputesPerBuyerReached.into()
    );

    // Rejected dispute leaves the escrow untouched and the count unchanged.
    assert_eq!(client.get_buyer_open_dispute_count(&buyer), 2);
    assert_eq!(client.get_active_dispute_count(), 2);
}

#[test]
fn test_resolve_decrements_count_and_frees_slot() {
    let (env, admin, buyer, seller, arbiter, client, token) = setup();

    client.set_max_open_disputes_per_buyer(&admin, &1);

    let e1 = open_escrow(&env, &client, &buyer, &seller, &arbiter, &token);
    let e2 = open_escrow(&env, &client, &buyer, &seller, &arbiter, &token);
    dispute(&env, &client, &buyer, e1);
    assert_eq!(client.get_buyer_open_dispute_count(&buyer), 1);

    client.resolve_dispute(&arbiter, &e1, &100, &BytesN::from_array(&env, &[0u8; 32]));
    assert_eq!(client.get_buyer_open_dispute_count(&buyer), 0);

    // The freed slot allows a new dispute.
    dispute(&env, &client, &buyer, e2);
    assert_eq!(client.get_buyer_open_dispute_count(&buyer), 1);
}

#[test]
fn test_timeout_decrements_count_and_frees_slot() {
    let (env, admin, buyer, seller, arbiter, client, token) = setup();

    client.set_max_open_disputes_per_buyer(&admin, &1);

    let e1 = open_escrow(&env, &client, &buyer, &seller, &arbiter, &token);
    let e2 = open_escrow(&env, &client, &buyer, &seller, &arbiter, &token);
    dispute(&env, &client, &buyer, e1);
    assert_eq!(client.get_buyer_open_dispute_count(&buyer), 1);

    // Arbiter never rules: push past the default 7-day dispute timeout.
    env.ledger().with_mut(|li| {
        li.timestamp += 8 * 24 * 60 * 60;
    });
    client.enforce_dispute_timeout(&e1);
    assert_eq!(client.get_buyer_open_dispute_count(&buyer), 0);

    dispute(&env, &client, &buyer, e2);
    assert_eq!(client.get_buyer_open_dispute_count(&buyer), 1);
}

#[test]
fn test_cap_is_tracked_per_buyer() {
    let (env, admin, buyer, seller, arbiter, client, token) = setup();

    let buyer2 = Address::generate(&env);
    TokenAdminClient::new(&env, &token).mint(&buyer2, &10_000);

    client.set_max_open_disputes_per_buyer(&admin, &1);

    let e1 = open_escrow(&env, &client, &buyer, &seller, &arbiter, &token);
    let e2 = open_escrow(&env, &client, &buyer2, &seller, &arbiter, &token);
    dispute(&env, &client, &buyer, e1);
    dispute(&env, &client, &buyer2, e2);

    assert_eq!(client.get_buyer_open_dispute_count(&buyer), 1);
    assert_eq!(client.get_buyer_open_dispute_count(&buyer2), 1);
}

#[test]
fn test_only_admin_can_set_cap() {
    let (env, _admin, _buyer, _seller, _arbiter, client, _token) = setup();

    let stranger = Address::generate(&env);
    let result = client.try_set_max_open_disputes_per_buyer(&stranger, &1);
    assert_eq!(
        result.unwrap_err().unwrap(),
        EscrowErrorExt5::OnlyAdminCanSetMaxOpenDisputesPerBuyer.into()
    );
}
