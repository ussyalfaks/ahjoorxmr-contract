#![cfg(test)]
//! #1248: a seller can receive an escrow release in a preferred token. The payout is
//! swapped through the admin-configured router under a slippage guard, and falls back
//! to the escrow token on any swap failure. Both outcomes emit an event.

use super::*;
use ahjoor_token_whitelist::{TokenWhitelistContract, TokenWhitelistContractClient};
use soroban_sdk::{
    contract, contractimpl,
    testutils::{Address as _, Events, Ledger},
    token::{Client as TokenClient, StellarAssetClient as TokenAdminClient},
    IntoVal, Symbol, Val,
};

/// Mock DEX router. Output = input * rate_bps / 10_000. Reverts when output is below
/// `min_output`, like a real router would. Pulls input from `from` via allowance.
#[contract]
pub struct MockSwapRouter;

#[contractimpl]
impl MockSwapRouter {
    pub fn set_rate_bps(env: Env, rate_bps: u32) {
        env.storage().instance().set(&Symbol::new(&env, "rate"), &rate_bps);
    }

    pub fn swap(
        env: Env,
        from: Address,
        input_token: Address,
        output_token: Address,
        input_amount: i128,
        min_output: i128,
        recipient: Address,
    ) -> i128 {
        let rate: u32 = env
            .storage()
            .instance()
            .get(&Symbol::new(&env, "rate"))
            .unwrap_or(10_000);
        let out = input_amount * rate as i128 / 10_000;
        if out < min_output {
            panic!("slippage");
        }
        let me = env.current_contract_address();
        TokenClient::new(&env, &input_token).transfer_from(&me, &from, &me, &input_amount);
        TokenClient::new(&env, &output_token).transfer(&me, &recipient, &out);
        out
    }
}

struct Setup<'a> {
    env: Env,
    admin: Address,
    buyer: Address,
    seller: Address,
    arbiter: Address,
    client: AhjoorEscrowContractClient<'a>,
    whitelist: TokenWhitelistContractClient<'a>,
    router: Address,
    token_in: Address,
    token_out: Address,
    token_in_client: TokenClient<'a>,
    token_out_client: TokenClient<'a>,
}

const ESCROW_AMOUNT: i128 = 1_000;
const SLIPPAGE_BPS: u32 = 100; // 1%

fn setup<'a>() -> Setup<'a> {
    let env = Env::default();
    env.mock_all_auths();
    let admin = Address::generate(&env);
    let buyer = Address::generate(&env);
    let seller = Address::generate(&env);
    let arbiter = Address::generate(&env);

    let client = AhjoorEscrowContractClient::new(&env, &env.register(AhjoorEscrowContract, ()));
    client.initialize(&admin);
    let whitelist =
        TokenWhitelistContractClient::new(&env, &env.register(TokenWhitelistContract, ()));
    whitelist.initialize(&admin);
    client.set_token_whitelist_contract(&admin, &whitelist.address);

    let token_in = env.register_stellar_asset_contract_v2(admin.clone()).address();
    let token_out = env.register_stellar_asset_contract_v2(admin.clone()).address();
    TokenAdminClient::new(&env, &token_in).mint(&buyer, &10_000);
    whitelist.add_token(&admin, &token_in);
    whitelist.add_token(&admin, &token_out);
    whitelist.allow_swap_pair(&admin, &token_in, &token_out, &500);

    let router = env.register(MockSwapRouter, ());
    TokenAdminClient::new(&env, &token_out).mint(&router, &1_000_000);
    MockSwapRouterClient::new(&env, &router).set_rate_bps(&10_000);

    client.set_swap_router(&admin, &router);
    client.set_max_swap_slippage_bps(&admin, &SLIPPAGE_BPS);

    let token_in_client = TokenClient::new(&env, &token_in);
    let token_out_client = TokenClient::new(&env, &token_out);
    Setup {
        env,
        admin,
        buyer,
        seller,
        arbiter,
        client,
        whitelist,
        router,
        token_in,
        token_out,
        token_in_client,
        token_out_client,
    }
}

fn create_escrow(s: &Setup) -> u32 {
    let deadline = s.env.ledger().timestamp() + 10_000;
    s.client.create_escrow(
        &s.buyer,
        &s.seller,
        &s.arbiter,
        &ESCROW_AMOUNT,
        &s.token_in,
        &deadline,
        &None,
        &Vec::new(&s.env),
        &false,
        &0u32,
    )
}

fn has_event(s: &Setup, name: &str) -> bool {
    let topics: Vec<Val> = (Symbol::new(&s.env, name),).into_val(&s.env);
    s.env.events().all().iter().any(|ev| ev.1 == topics)
}

#[test]
fn test_release_pays_seller_in_preferred_token() {
    let s = setup();
    let id = create_escrow(&s);
    s.client.set_preferred_payout_token(&s.seller, &id, &s.token_out);
    assert_eq!(s.client.get_preferred_payout_token(&id), Some(s.token_out.clone()));

    // 1% worse than par: exactly at the slippage floor (1000 * 9900 / 10000 = 990).
    MockSwapRouterClient::new(&s.env, &s.router).set_rate_bps(&9_900);
    s.client.release_escrow(&s.buyer, &id);

    assert_eq!(s.client.get_escrow(&id).status, EscrowStatus::Released);
    assert_eq!(s.token_out_client.balance(&s.seller), 990);
    assert_eq!(s.token_in_client.balance(&s.seller), 0);
    assert!(has_event(&s, "payout_swapped"));
    assert!(!has_event(&s, "payout_swap_fallback"));
}

#[test]
fn test_slippage_failure_falls_back_to_escrow_token() {
    let s = setup();
    let id = create_escrow(&s);
    s.client.set_preferred_payout_token(&s.seller, &id, &s.token_out);

    // Router would give 900 < 990 minimum: the router reverts, so we pay the escrow token.
    MockSwapRouterClient::new(&s.env, &s.router).set_rate_bps(&9_000);
    s.client.release_escrow(&s.buyer, &id);

    assert_eq!(s.client.get_escrow(&id).status, EscrowStatus::Released);
    assert_eq!(s.token_in_client.balance(&s.seller), ESCROW_AMOUNT);
    assert_eq!(s.token_out_client.balance(&s.seller), 0);
    assert_eq!(s.token_out_client.balance(&s.router), 1_000_000);
    // The router's allowance is cleared so nothing stays pullable.
    assert_eq!(s.token_in_client.allowance(&s.client.address, &s.router), 0);
    assert!(has_event(&s, "payout_swap_fallback"));
    assert!(!has_event(&s, "payout_swapped"));
}

#[test]
fn test_pair_removed_before_release_falls_back() {
    let s = setup();
    let id = create_escrow(&s);
    s.client.set_preferred_payout_token(&s.seller, &id, &s.token_out);

    s.whitelist.disallow_swap_pair(&s.admin, &s.token_in, &s.token_out);
    s.client.release_escrow(&s.buyer, &id);

    assert_eq!(s.token_in_client.balance(&s.seller), ESCROW_AMOUNT);
    assert_eq!(s.token_out_client.balance(&s.seller), 0);
    assert!(has_event(&s, "payout_swap_fallback"));
}

#[test]
fn test_release_without_preference_pays_escrow_token_without_swap() {
    let s = setup();
    let id = create_escrow(&s);

    s.client.release_escrow(&s.buyer, &id);

    assert_eq!(s.token_in_client.balance(&s.seller), ESCROW_AMOUNT);
    assert!(!has_event(&s, "payout_swapped"));
    assert!(!has_event(&s, "payout_swap_fallback"));
}

#[test]
fn test_setting_escrow_token_clears_preference() {
    let s = setup();
    let id = create_escrow(&s);
    s.client.set_preferred_payout_token(&s.seller, &id, &s.token_out);
    s.client.set_preferred_payout_token(&s.seller, &id, &s.token_in);
    assert_eq!(s.client.get_preferred_payout_token(&id), None);
}

#[test]
fn test_only_escrow_seller_can_set_preferred_token() {
    let s = setup();
    let id = create_escrow(&s);
    let outsider = Address::generate(&s.env);
    assert!(s
        .client
        .try_set_preferred_payout_token(&outsider, &id, &s.token_out)
        .is_err());
    assert_eq!(s.client.get_preferred_payout_token(&id), None);
}

#[test]
fn test_preferred_token_must_have_allowlisted_swap_pair() {
    let s = setup();
    let id = create_escrow(&s);
    let unpaired = s.env.register_stellar_asset_contract_v2(s.admin.clone()).address();
    s.whitelist.add_token(&s.admin, &unpaired);

    assert!(s
        .client
        .try_set_preferred_payout_token(&s.seller, &id, &unpaired)
        .is_err());
    assert_eq!(s.client.get_preferred_payout_token(&id), None);
}

#[test]
fn test_admin_configures_router_and_slippage() {
    let s = setup();
    let other_router = Address::generate(&s.env);
    assert_eq!(s.client.get_swap_router(), Some(s.router.clone()));
    assert_eq!(s.client.get_max_swap_slippage_bps(), SLIPPAGE_BPS);

    s.client.set_swap_router(&s.admin, &other_router);
    s.client.set_max_swap_slippage_bps(&s.admin, &250);
    assert_eq!(s.client.get_swap_router(), Some(other_router.clone()));
    assert_eq!(s.client.get_max_swap_slippage_bps(), 250);

    let outsider = Address::generate(&s.env);
    assert!(s.client.try_set_swap_router(&outsider, &s.router).is_err());
    assert!(s.client.try_set_max_swap_slippage_bps(&outsider, &1).is_err());
    assert!(s.client.try_set_max_swap_slippage_bps(&s.admin, &10_001).is_err());
    assert_eq!(s.client.get_swap_router(), Some(other_router));
    assert_eq!(s.client.get_max_swap_slippage_bps(), 250);
}
