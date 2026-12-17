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

fn campaign_id(env: &Env, seed: u8) -> BytesN<32> {
    let mut bytes = [0u8; 32];
    bytes[0] = seed;
    BytesN::from_array(env, &bytes)
}

#[test]
fn test_create_campaign_stores_goal_token_and_deadline() {
    let s = setup();
    let id = campaign_id(&s.env, 1);
    let deadline = s.env.ledger().timestamp() + 1000;

    s.client.create_campaign(&s.merchant, &s.token_addr, &id, &500, &deadline);

    let campaign = s.client.get_campaign(&id);
    assert_eq!(campaign.merchant, s.merchant);
    assert_eq!(campaign.token, s.token_addr);
    assert_eq!(campaign.goal, 500);
    assert_eq!(campaign.deadline, deadline);
    assert_eq!(campaign.raised, 0);
    assert!(!campaign.settled);
}

#[test]
fn test_pledges_are_held_by_contract() {
    let s = setup();
    let backer_a = Address::generate(&s.env);
    let backer_b = Address::generate(&s.env);
    TokenAdminClient::new(&s.env, &s.token_addr).mint(&backer_a, &1000);
    TokenAdminClient::new(&s.env, &s.token_addr).mint(&backer_b, &1000);
    let id = campaign_id(&s.env, 2);
    let deadline = s.env.ledger().timestamp() + 1000;
    s.client.create_campaign(&s.merchant, &s.token_addr, &id, &500, &deadline);

    s.client.pledge_campaign(&backer_a, &id, &200);
    s.client.pledge_campaign(&backer_b, &id, &150);

    assert_eq!(s.token_client.balance(&backer_a), 800);
    assert_eq!(s.token_client.balance(&s.client.address), 350);
    assert_eq!(s.client.get_campaign(&id).raised, 350);
    assert_eq!(s.client.get_campaign_pledge(&id, &backer_a), 200);
    assert_eq!(s.client.get_campaign_pledge(&id, &backer_b), 150);
}

#[test]
fn test_success_goal_reached_merchant_settles() {
    let s = setup();
    let backer_a = Address::generate(&s.env);
    let backer_b = Address::generate(&s.env);
    TokenAdminClient::new(&s.env, &s.token_addr).mint(&backer_a, &1000);
    TokenAdminClient::new(&s.env, &s.token_addr).mint(&backer_b, &1000);
    let id = campaign_id(&s.env, 3);
    let deadline = s.env.ledger().timestamp() + 1000;
    s.client.create_campaign(&s.merchant, &s.token_addr, &id, &500, &deadline);
    s.client.pledge_campaign(&backer_a, &id, &300);
    s.client.pledge_campaign(&backer_b, &id, &200);

    let paid = s.client.settle_campaign(&s.merchant, &id);

    assert_eq!(paid, 500);
    assert_eq!(s.token_client.balance(&s.merchant), 500);
    assert_eq!(s.token_client.balance(&s.client.address), 0);
    assert!(s.client.get_campaign(&id).settled);
}

#[test]
#[should_panic(expected = "Campaign goal has not been reached")]
fn test_settle_below_goal_panics() {
    let s = setup();
    let backer = Address::generate(&s.env);
    TokenAdminClient::new(&s.env, &s.token_addr).mint(&backer, &1000);
    let id = campaign_id(&s.env, 4);
    let deadline = s.env.ledger().timestamp() + 1000;
    s.client.create_campaign(&s.merchant, &s.token_addr, &id, &500, &deadline);
    s.client.pledge_campaign(&backer, &id, &499);

    s.client.settle_campaign(&s.merchant, &id);
}

#[test]
#[should_panic(expected = "Only the campaign merchant can settle it")]
fn test_non_merchant_cannot_settle() {
    let s = setup();
    let backer = Address::generate(&s.env);
    let other = Address::generate(&s.env);
    TokenAdminClient::new(&s.env, &s.token_addr).mint(&backer, &1000);
    let id = campaign_id(&s.env, 5);
    let deadline = s.env.ledger().timestamp() + 1000;
    s.client.create_campaign(&s.merchant, &s.token_addr, &id, &500, &deadline);
    s.client.pledge_campaign(&backer, &id, &500);

    s.client.settle_campaign(&other, &id);
}

#[test]
fn test_failure_backers_reclaim_after_deadline() {
    let s = setup();
    let backer_a = Address::generate(&s.env);
    let backer_b = Address::generate(&s.env);
    TokenAdminClient::new(&s.env, &s.token_addr).mint(&backer_a, &1000);
    TokenAdminClient::new(&s.env, &s.token_addr).mint(&backer_b, &1000);
    let id = campaign_id(&s.env, 6);
    let deadline = s.env.ledger().timestamp() + 1000;
    s.client.create_campaign(&s.merchant, &s.token_addr, &id, &500, &deadline);
    s.client.pledge_campaign(&backer_a, &id, &200);
    s.client.pledge_campaign(&backer_b, &id, &100);

    s.env.ledger().with_mut(|l| l.timestamp = deadline + 1);

    assert_eq!(s.client.reclaim_campaign_pledge(&backer_a, &id), 200);
    assert_eq!(s.client.reclaim_campaign_pledge(&backer_b, &id), 100);

    assert_eq!(s.token_client.balance(&backer_a), 1000);
    assert_eq!(s.token_client.balance(&backer_b), 1000);
    assert_eq!(s.token_client.balance(&s.client.address), 0);
    assert_eq!(s.client.get_campaign(&id).raised, 0);
    assert_eq!(s.client.get_campaign_pledge(&id, &backer_a), 0);
}

#[test]
#[should_panic(expected = "Campaign has not ended")]
fn test_reclaim_before_deadline_panics() {
    let s = setup();
    let backer = Address::generate(&s.env);
    TokenAdminClient::new(&s.env, &s.token_addr).mint(&backer, &1000);
    let id = campaign_id(&s.env, 7);
    let deadline = s.env.ledger().timestamp() + 1000;
    s.client.create_campaign(&s.merchant, &s.token_addr, &id, &500, &deadline);
    s.client.pledge_campaign(&backer, &id, &200);

    s.client.reclaim_campaign_pledge(&backer, &id);
}

#[test]
#[should_panic(expected = "Campaign goal was reached; pledges cannot be reclaimed")]
fn test_reclaim_when_goal_reached_panics() {
    let s = setup();
    let backer = Address::generate(&s.env);
    TokenAdminClient::new(&s.env, &s.token_addr).mint(&backer, &1000);
    let id = campaign_id(&s.env, 8);
    let deadline = s.env.ledger().timestamp() + 1000;
    s.client.create_campaign(&s.merchant, &s.token_addr, &id, &500, &deadline);
    s.client.pledge_campaign(&backer, &id, &500);

    s.env.ledger().with_mut(|l| l.timestamp = deadline + 1);
    s.client.reclaim_campaign_pledge(&backer, &id);
}

#[test]
#[should_panic(expected = "No pledge to reclaim")]
fn test_reclaim_twice_panics() {
    let s = setup();
    let backer = Address::generate(&s.env);
    TokenAdminClient::new(&s.env, &s.token_addr).mint(&backer, &1000);
    let id = campaign_id(&s.env, 9);
    let deadline = s.env.ledger().timestamp() + 1000;
    s.client.create_campaign(&s.merchant, &s.token_addr, &id, &500, &deadline);
    s.client.pledge_campaign(&backer, &id, &200);

    s.env.ledger().with_mut(|l| l.timestamp = deadline + 1);
    s.client.reclaim_campaign_pledge(&backer, &id);
    s.client.reclaim_campaign_pledge(&backer, &id);
}

#[test]
#[should_panic(expected = "Campaign deadline has passed")]
fn test_pledge_after_deadline_panics() {
    let s = setup();
    let backer = Address::generate(&s.env);
    TokenAdminClient::new(&s.env, &s.token_addr).mint(&backer, &1000);
    let id = campaign_id(&s.env, 10);
    let deadline = s.env.ledger().timestamp() + 1000;
    s.client.create_campaign(&s.merchant, &s.token_addr, &id, &500, &deadline);

    s.env.ledger().with_mut(|l| l.timestamp = deadline + 1);
    s.client.pledge_campaign(&backer, &id, &200);
}
