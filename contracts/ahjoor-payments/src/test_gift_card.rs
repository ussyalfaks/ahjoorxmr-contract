#![cfg(test)]
use super::*;
use soroban_sdk::token::Client as TokenClient;
use soroban_sdk::token::StellarAssetClient as TokenAdminClient;
use soroban_sdk::{testutils::{Address as _, Ledger}, Address, BytesN, Env};

struct Setup<'a> {
    env: Env,
    client: AhjoorPaymentsContractClient<'a>,
    merchant: Address,
    token_addr: Address,
    token_client: TokenClient<'a>,
}

fn setup<'a>() -> Setup<'a> {
    let env = Env::default();
    env.mock_all_auths();

    let contract_id = env.register(AhjoorPaymentsContract, ());
    let client = AhjoorPaymentsContractClient::new(&env, &contract_id);

    let admin = Address::generate(&env);
    let fee_recipient = Address::generate(&env);
    let merchant = Address::generate(&env);
    let token_addr = env.register_stellar_asset_contract_v2(admin.clone()).address();
    let token_client = TokenClient::new(&env, &token_addr);

    client.initialize(&admin, &fee_recipient, &0);
    client.set_merchant_open_mode(&true);

    Setup { env, client, merchant, token_addr, token_client }
}

fn code_hash(env: &Env, seed: u8) -> BytesN<32> {
    let mut bytes = [0u8; 32];
    bytes[0] = seed;
    BytesN::from_array(env, &bytes)
}

#[test]
fn test_buy_gift_card_holds_funds_in_contract() {
    let s = setup();
    let purchaser = Address::generate(&s.env);
    TokenAdminClient::new(&s.env, &s.token_addr).mint(&purchaser, &1000);
    let expiry = s.env.ledger().timestamp() + 1000;
    let hash = code_hash(&s.env, 1);

    s.client.buy_gift_card(&purchaser, &s.merchant, &s.token_addr, &600, &hash, &expiry);

    assert_eq!(s.token_client.balance(&purchaser), 400);
    assert_eq!(s.token_client.balance(&s.client.address), 600);
    let card = s.client.get_gift_card(&hash);
    assert_eq!(card.balance, 600);
    assert_eq!(card.holder, purchaser);
    assert_eq!(card.purchaser, purchaser);
    assert_eq!(card.merchant, s.merchant);
}

#[test]
fn test_transfer_then_partial_redeem_tracks_balance() {
    let s = setup();
    let purchaser = Address::generate(&s.env);
    let recipient = Address::generate(&s.env);
    TokenAdminClient::new(&s.env, &s.token_addr).mint(&purchaser, &1000);
    let expiry = s.env.ledger().timestamp() + 1000;
    let hash = code_hash(&s.env, 2);

    s.client.buy_gift_card(&purchaser, &s.merchant, &s.token_addr, &600, &hash, &expiry);
    s.client.transfer_gift_card(&purchaser, &hash, &recipient);
    assert_eq!(s.client.get_gift_card(&hash).holder, recipient);

    s.client.redeem_gift_card(&recipient, &hash, &250);
    assert_eq!(s.client.get_gift_card(&hash).balance, 350);
    assert_eq!(s.token_client.balance(&s.merchant), 250);
    assert_eq!(s.token_client.balance(&s.client.address), 350);
}

#[test]
#[should_panic(expected = "Only the gift card holder can redeem it")]
fn test_non_holder_cannot_redeem() {
    let s = setup();
    let purchaser = Address::generate(&s.env);
    let other = Address::generate(&s.env);
    TokenAdminClient::new(&s.env, &s.token_addr).mint(&purchaser, &1000);
    let expiry = s.env.ledger().timestamp() + 1000;
    let hash = code_hash(&s.env, 3);

    s.client.buy_gift_card(&purchaser, &s.merchant, &s.token_addr, &600, &hash, &expiry);
    s.client.redeem_gift_card(&other, &hash, &100);
}

#[test]
#[should_panic(expected = "Redemption amount exceeds gift card balance")]
fn test_redeem_over_balance_panics() {
    let s = setup();
    let purchaser = Address::generate(&s.env);
    TokenAdminClient::new(&s.env, &s.token_addr).mint(&purchaser, &1000);
    let expiry = s.env.ledger().timestamp() + 1000;
    let hash = code_hash(&s.env, 4);

    s.client.buy_gift_card(&purchaser, &s.merchant, &s.token_addr, &600, &hash, &expiry);
    s.client.redeem_gift_card(&purchaser, &hash, &601);
}

#[test]
fn test_purchaser_reclaims_unredeemed_balance_after_expiry() {
    let s = setup();
    let purchaser = Address::generate(&s.env);
    TokenAdminClient::new(&s.env, &s.token_addr).mint(&purchaser, &1000);
    let expiry = s.env.ledger().timestamp() + 1000;
    let hash = code_hash(&s.env, 5);

    s.client.buy_gift_card(&purchaser, &s.merchant, &s.token_addr, &600, &hash, &expiry);
    s.client.redeem_gift_card(&purchaser, &hash, &200);

    s.env.ledger().with_mut(|l| l.timestamp = expiry + 1);
    let reclaimed = s.client.reclaim_gift_card(&purchaser, &hash);

    assert_eq!(reclaimed, 400);
    assert_eq!(s.token_client.balance(&purchaser), 800);
    assert_eq!(s.token_client.balance(&s.client.address), 0);
    assert_eq!(s.client.get_gift_card(&hash).balance, 0);
}

#[test]
#[should_panic(expected = "Gift card has not expired")]
fn test_reclaim_before_expiry_panics() {
    let s = setup();
    let purchaser = Address::generate(&s.env);
    TokenAdminClient::new(&s.env, &s.token_addr).mint(&purchaser, &1000);
    let expiry = s.env.ledger().timestamp() + 1000;
    let hash = code_hash(&s.env, 6);

    s.client.buy_gift_card(&purchaser, &s.merchant, &s.token_addr, &600, &hash, &expiry);
    s.client.reclaim_gift_card(&purchaser, &hash);
}

#[test]
#[should_panic(expected = "Gift card has expired")]
fn test_redeem_after_expiry_panics() {
    let s = setup();
    let purchaser = Address::generate(&s.env);
    TokenAdminClient::new(&s.env, &s.token_addr).mint(&purchaser, &1000);
    let expiry = s.env.ledger().timestamp() + 1000;
    let hash = code_hash(&s.env, 7);

    s.client.buy_gift_card(&purchaser, &s.merchant, &s.token_addr, &600, &hash, &expiry);
    s.env.ledger().with_mut(|l| l.timestamp = expiry + 1);
    s.client.redeem_gift_card(&purchaser, &hash, &100);
}
