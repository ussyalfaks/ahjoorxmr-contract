#![cfg(test)]
use super::*;
use soroban_sdk::token::Client as TokenClient;
use soroban_sdk::token::StellarAssetClient as TokenAdminClient;
use soroban_sdk::{testutils::Address as _, Address, Env, Vec};

/// Global protocol fee used by every test: 100 bps (1%).
const GLOBAL_FEE_BPS: u32 = 100;

struct TestSetup<'a> {
    env: Env,
    client: AhjoorEscrowContractClient<'a>,
    admin: Address,
    volatile: Address,
    stable: Address,
    buyer: Address,
    seller: Address,
    arbiter: Address,
    sponsor: Address,
}

fn setup<'a>() -> TestSetup<'a> {
    let env = Env::default();
    env.mock_all_auths();

    let contract_id = env.register(AhjoorEscrowContract, ());
    let client = AhjoorEscrowContractClient::new(&env, &contract_id);

    let admin = Address::generate(&env);
    let volatile = env
        .register_stellar_asset_contract_v2(admin.clone())
        .address();
    let stable = env
        .register_stellar_asset_contract_v2(admin.clone())
        .address();

    client.initialize(&admin);
    client.add_allowed_token(&admin, &volatile);
    client.add_allowed_token(&admin, &stable);

    let buyer = Address::generate(&env);
    let sponsor = Address::generate(&env);
    for token in [&volatile, &stable] {
        let token_admin = TokenAdminClient::new(&env, token);
        token_admin.mint(&buyer, &100_000);
        token_admin.mint(&sponsor, &100_000);
    }

    client.update_protocol_fee(&admin, &GLOBAL_FEE_BPS, &Address::generate(&env));

    TestSetup {
        env: env.clone(),
        client,
        admin,
        volatile,
        stable,
        buyer,
        seller: Address::generate(&env),
        arbiter: Address::generate(&env),
        sponsor,
    }
}

fn create_escrow(s: &TestSetup, token: &Address) -> u32 {
    let deadline = s.env.ledger().timestamp() + 1_000;
    s.client.create_escrow(
        &s.buyer,
        &s.seller,
        &s.arbiter,
        &10_000,
        token,
        &deadline,
        &None,
        &Vec::new(&s.env),
        &false,
        &0u32,
    )
}

/// Releases a fresh escrow in `token` and returns the protocol fee accrued for it.
fn accrued_fee_after_release(s: &TestSetup, token: &Address) -> i128 {
    let before = s.client.get_accrued_fees(token);
    let escrow_id = create_escrow(s, token);
    s.client.release_escrow(&s.buyer, &escrow_id);
    s.client.get_accrued_fees(token) - before
}

#[test]
fn test_no_override_uses_global_fee() {
    let s = setup();
    assert_eq!(s.client.get_protocol_fee_for_token(&s.volatile), GLOBAL_FEE_BPS);
    assert_eq!(s.client.get_protocol_fee_for_token(&s.stable), GLOBAL_FEE_BPS);
    assert_eq!(accrued_fee_after_release(&s, &s.volatile), 100);
}

#[test]
fn test_override_applies_only_to_its_token() {
    let s = setup();
    s.client
        .set_token_protocol_fee_override(&s.admin, &s.stable, &Some(10));

    assert_eq!(s.client.get_protocol_fee_for_token(&s.stable), 10);
    assert_eq!(s.client.get_protocol_fee_for_token(&s.volatile), GLOBAL_FEE_BPS);

    assert_eq!(accrued_fee_after_release(&s, &s.stable), 10);
    assert_eq!(accrued_fee_after_release(&s, &s.volatile), 100);
}

#[test]
fn test_zero_override_waives_fee_for_token() {
    let s = setup();
    s.client
        .set_token_protocol_fee_override(&s.admin, &s.stable, &Some(0));

    assert_eq!(s.client.get_protocol_fee_for_token(&s.stable), 0);
    assert_eq!(accrued_fee_after_release(&s, &s.stable), 0);
    assert_eq!(s.client.get_accrued_fees(&s.stable), 0);
}

#[test]
fn test_override_applies_to_sponsored_fee() {
    let s = setup();
    s.client
        .set_token_protocol_fee_override(&s.admin, &s.volatile, &Some(50));
    let escrow_id = create_escrow(&s, &s.volatile);

    let sponsored = s.client.sponsor_escrow_fee(&s.sponsor, &escrow_id);
    assert_eq!(sponsored, 50);
}

#[test]
fn test_override_can_raise_fee_above_global() {
    let s = setup();
    s.client
        .set_token_protocol_fee_override(&s.admin, &s.volatile, &Some(200));

    assert_eq!(accrued_fee_after_release(&s, &s.volatile), 200);
    assert_eq!(accrued_fee_after_release(&s, &s.stable), 100);
}

#[test]
fn test_removing_override_falls_back_to_global_fee() {
    let s = setup();
    s.client
        .set_token_protocol_fee_override(&s.admin, &s.stable, &Some(10));
    s.client
        .set_token_protocol_fee_override(&s.admin, &s.stable, &None);

    assert_eq!(s.client.get_protocol_fee_for_token(&s.stable), GLOBAL_FEE_BPS);
    assert_eq!(accrued_fee_after_release(&s, &s.stable), 100);
}

#[test]
fn test_global_fee_change_reaches_tokens_without_override() {
    let s = setup();
    s.client
        .set_token_protocol_fee_override(&s.admin, &s.stable, &Some(10));
    s.client
        .update_protocol_fee(&s.admin, &150, &Address::generate(&s.env));

    assert_eq!(s.client.get_protocol_fee_for_token(&s.volatile), 150);
    assert_eq!(s.client.get_protocol_fee_for_token(&s.stable), 10);
}

#[test]
fn test_override_at_maximum_accepted() {
    let s = setup();
    s.client
        .set_token_protocol_fee_override(&s.admin, &s.stable, &Some(200));
    assert_eq!(s.client.get_protocol_fee_for_token(&s.stable), 200);
}

#[test]
fn test_override_above_maximum_rejected() {
    let s = setup();
    assert!(s
        .client
        .try_set_token_protocol_fee_override(&s.admin, &s.stable, &Some(201))
        .is_err());
    assert_eq!(s.client.get_protocol_fee_for_token(&s.stable), GLOBAL_FEE_BPS);
}

#[test]
fn test_non_admin_cannot_set_or_remove_override() {
    let s = setup();
    let stranger = Address::generate(&s.env);
    assert!(s
        .client
        .try_set_token_protocol_fee_override(&stranger, &s.stable, &Some(10))
        .is_err());

    s.client
        .set_token_protocol_fee_override(&s.admin, &s.stable, &Some(10));
    assert!(s
        .client
        .try_set_token_protocol_fee_override(&stranger, &s.stable, &None)
        .is_err());
    assert_eq!(s.client.get_protocol_fee_for_token(&s.stable), 10);
}
