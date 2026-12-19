//! Tests for multi-asset escrows: `create_multi_asset_escrow`,
//! `release_multi_asset_escrow`, `refund_multi_asset_escrow`,
//! `partial_release_multi_asset`, `dispute_multi_asset_escrow`,
//! `resolve_multi_asset_dispute`, and `get_multi_asset_escrow`.
//!
//! A multi-asset escrow locks several distinct tokens at once under one
//! buyer/seller agreement. Partial releases take the same bps share of every
//! asset; release, refund and dispute resolution settle the remaining balance
//! of every asset together.

#![cfg(test)]
use super::*;

use soroban_sdk::token::Client as TokenClient;
use soroban_sdk::token::StellarAssetClient as TokenAdminClient;
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    Address, BytesN, Env, String, Vec,
};

struct Setup<'a> {
    env: Env,
    client: AhjoorEscrowContractClient<'a>,
    token_a: Address,
    token_a_client: TokenClient<'a>,
    token_a_admin: TokenAdminClient<'a>,
    token_b: Address,
    token_b_client: TokenClient<'a>,
    token_b_admin: TokenAdminClient<'a>,
}

fn setup<'a>() -> Setup<'a> {
    let env = Env::default();
    env.mock_all_auths();

    let contract_id = env.register(AhjoorEscrowContract, ());
    let client = AhjoorEscrowContractClient::new(&env, &contract_id);

    let admin = Address::generate(&env);
    let token_a = env
        .register_stellar_asset_contract_v2(admin.clone())
        .address();
    let token_b = env
        .register_stellar_asset_contract_v2(admin.clone())
        .address();

    client.initialize(&admin);

    Setup {
        client,
        token_a_client: TokenClient::new(&env, &token_a),
        token_a_admin: TokenAdminClient::new(&env, &token_a),
        token_a,
        token_b_client: TokenClient::new(&env, &token_b),
        token_b_admin: TokenAdminClient::new(&env, &token_b),
        token_b,
        env,
    }
}

fn assets_vec(env: &Env, pairs: &[(Address, i128)]) -> Vec<AssetAllocation> {
    let mut v = Vec::new(env);
    for (token, amount) in pairs {
        v.push_back(AssetAllocation {
            token: token.clone(),
            amount: *amount,
        });
    }
    v
}

fn sellers_vec(env: &Env, pairs: &[(Address, u32)]) -> Vec<(Address, u32)> {
    let mut v = Vec::new(env);
    for (addr, bps) in pairs {
        v.push_back((addr.clone(), *bps));
    }
    v
}

// ===========================================================================
//  create_multi_asset_escrow
// ===========================================================================

#[test]
fn test_create_pulls_every_asset_from_buyer() {
    let s = setup();
    let buyer = Address::generate(&s.env);
    let seller = Address::generate(&s.env);
    let arbiter = Address::generate(&s.env);

    s.token_a_admin.mint(&buyer, &1_000);
    s.token_b_admin.mint(&buyer, &500);

    let assets = assets_vec(&s.env, &[(s.token_a.clone(), 1_000), (s.token_b.clone(), 500)]);
    let deadline = s.env.ledger().timestamp() + 10_000;

    let escrow_id = s.client.create_multi_asset_escrow(
        &buyer,
        &seller,
        &Vec::new(&s.env),
        &arbiter,
        &assets,
        &deadline,
        &None,
    );

    assert_eq!(escrow_id, 0);
    assert_eq!(s.token_a_client.balance(&buyer), 0);
    assert_eq!(s.token_b_client.balance(&buyer), 0);
    assert_eq!(s.token_a_client.balance(&s.client.address), 1_000);
    assert_eq!(s.token_b_client.balance(&s.client.address), 500);

    let escrow = s.client.get_multi_asset_escrow(&escrow_id);
    assert_eq!(escrow.status, EscrowStatus::Active);
    assert_eq!(escrow.assets.len(), 2);
    assert_eq!(escrow.buyer, buyer);
    assert_eq!(escrow.arbiter, arbiter);
}

#[test]
fn test_create_rejects_empty_asset_list() {
    let s = setup();
    let buyer = Address::generate(&s.env);
    let deadline = s.env.ledger().timestamp() + 10_000;

    let result = s.client.try_create_multi_asset_escrow(
        &buyer,
        &Address::generate(&s.env),
        &Vec::new(&s.env),
        &Address::generate(&s.env),
        &Vec::new(&s.env),
        &deadline,
        &None,
    );
    assert!(result.is_err());
}

#[test]
fn test_create_rejects_non_positive_asset_amount() {
    let s = setup();
    let buyer = Address::generate(&s.env);
    let deadline = s.env.ledger().timestamp() + 10_000;
    let assets = assets_vec(&s.env, &[(s.token_a.clone(), 0)]);

    let result = s.client.try_create_multi_asset_escrow(
        &buyer,
        &Address::generate(&s.env),
        &Vec::new(&s.env),
        &Address::generate(&s.env),
        &assets,
        &deadline,
        &None,
    );
    assert!(result.is_err());
}

#[test]
fn test_create_rejects_duplicate_token_in_asset_list() {
    let s = setup();
    let buyer = Address::generate(&s.env);
    s.token_a_admin.mint(&buyer, &1_000);
    let deadline = s.env.ledger().timestamp() + 10_000;
    let assets = assets_vec(&s.env, &[(s.token_a.clone(), 500), (s.token_a.clone(), 500)]);

    let result = s.client.try_create_multi_asset_escrow(
        &buyer,
        &Address::generate(&s.env),
        &Vec::new(&s.env),
        &Address::generate(&s.env),
        &assets,
        &deadline,
        &None,
    );
    assert!(result.is_err());
}

#[test]
fn test_create_rejects_past_deadline() {
    let s = setup();
    let buyer = Address::generate(&s.env);
    s.token_a_admin.mint(&buyer, &1_000);
    let assets = assets_vec(&s.env, &[(s.token_a.clone(), 1_000)]);

    let result = s.client.try_create_multi_asset_escrow(
        &buyer,
        &Address::generate(&s.env),
        &Vec::new(&s.env),
        &Address::generate(&s.env),
        &assets,
        &0u64,
        &None,
    );
    assert!(result.is_err());
}

#[test]
fn test_create_rejects_seller_bps_not_summing_to_10000() {
    let s = setup();
    let buyer = Address::generate(&s.env);
    s.token_a_admin.mint(&buyer, &1_000);
    let assets = assets_vec(&s.env, &[(s.token_a.clone(), 1_000)]);
    let bad_sellers = sellers_vec(&s.env, &[
        (Address::generate(&s.env), 4_000),
        (Address::generate(&s.env), 4_000),
    ]);
    let deadline = s.env.ledger().timestamp() + 10_000;

    let result = s.client.try_create_multi_asset_escrow(
        &buyer,
        &Address::generate(&s.env),
        &bad_sellers,
        &Address::generate(&s.env),
        &assets,
        &deadline,
        &None,
    );
    assert!(result.is_err());
}

// ===========================================================================
//  release_multi_asset_escrow
// ===========================================================================

#[test]
fn test_release_transfers_every_asset_to_single_seller() {
    let s = setup();
    let buyer = Address::generate(&s.env);
    let seller = Address::generate(&s.env);
    let arbiter = Address::generate(&s.env);

    s.token_a_admin.mint(&buyer, &1_000);
    s.token_b_admin.mint(&buyer, &500);
    let assets = assets_vec(&s.env, &[(s.token_a.clone(), 1_000), (s.token_b.clone(), 500)]);
    let deadline = s.env.ledger().timestamp() + 10_000;

    let escrow_id = s.client.create_multi_asset_escrow(
        &buyer,
        &seller,
        &Vec::new(&s.env),
        &arbiter,
        &assets,
        &deadline,
        &None,
    );

    s.client.release_multi_asset_escrow(&buyer, &escrow_id);

    assert_eq!(s.token_a_client.balance(&seller), 1_000);
    assert_eq!(s.token_b_client.balance(&seller), 500);
    let escrow = s.client.get_multi_asset_escrow(&escrow_id);
    assert_eq!(escrow.status, EscrowStatus::Released);
}

#[test]
fn test_release_splits_every_asset_across_sellers_by_bps() {
    let s = setup();
    let buyer = Address::generate(&s.env);
    let seller_a = Address::generate(&s.env);
    let seller_b = Address::generate(&s.env);
    let arbiter = Address::generate(&s.env);

    s.token_a_admin.mint(&buyer, &1_000);
    s.token_b_admin.mint(&buyer, &200);
    let assets = assets_vec(&s.env, &[(s.token_a.clone(), 1_000), (s.token_b.clone(), 200)]);
    let sellers = sellers_vec(&s.env, &[(seller_a.clone(), 7_000), (seller_b.clone(), 3_000)]);
    let deadline = s.env.ledger().timestamp() + 10_000;

    let escrow_id = s.client.create_multi_asset_escrow(
        &buyer,
        &seller_a,
        &sellers,
        &arbiter,
        &assets,
        &deadline,
        &None,
    );

    s.client.release_multi_asset_escrow(&arbiter, &escrow_id);

    assert_eq!(s.token_a_client.balance(&seller_a), 700);
    assert_eq!(s.token_a_client.balance(&seller_b), 300);
    assert_eq!(s.token_b_client.balance(&seller_a), 140);
    assert_eq!(s.token_b_client.balance(&seller_b), 60);
}

#[test]
fn test_release_rejects_caller_other_than_buyer_or_arbiter() {
    let s = setup();
    let buyer = Address::generate(&s.env);
    let seller = Address::generate(&s.env);
    let arbiter = Address::generate(&s.env);
    let stranger = Address::generate(&s.env);

    s.token_a_admin.mint(&buyer, &1_000);
    let assets = assets_vec(&s.env, &[(s.token_a.clone(), 1_000)]);
    let deadline = s.env.ledger().timestamp() + 10_000;

    let escrow_id = s.client.create_multi_asset_escrow(
        &buyer,
        &seller,
        &Vec::new(&s.env),
        &arbiter,
        &assets,
        &deadline,
        &None,
    );

    let result = s.client.try_release_multi_asset_escrow(&stranger, &escrow_id);
    assert!(result.is_err());
}

#[test]
fn test_release_rejects_already_released_escrow() {
    let s = setup();
    let buyer = Address::generate(&s.env);
    let seller = Address::generate(&s.env);
    let arbiter = Address::generate(&s.env);

    s.token_a_admin.mint(&buyer, &1_000);
    let assets = assets_vec(&s.env, &[(s.token_a.clone(), 1_000)]);
    let deadline = s.env.ledger().timestamp() + 10_000;

    let escrow_id = s.client.create_multi_asset_escrow(
        &buyer,
        &seller,
        &Vec::new(&s.env),
        &arbiter,
        &assets,
        &deadline,
        &None,
    );

    s.client.release_multi_asset_escrow(&buyer, &escrow_id);
    let result = s.client.try_release_multi_asset_escrow(&buyer, &escrow_id);
    assert!(result.is_err());
}

#[test]
fn test_release_gives_rounding_dust_to_first_seller() {
    let s = setup();
    let buyer = Address::generate(&s.env);
    let seller_a = Address::generate(&s.env);
    let seller_b = Address::generate(&s.env);
    let seller_c = Address::generate(&s.env);
    let arbiter = Address::generate(&s.env);

    s.token_a_admin.mint(&buyer, &100);
    let assets = assets_vec(&s.env, &[(s.token_a.clone(), 100)]);
    let sellers = sellers_vec(
        &s.env,
        &[
            (seller_a.clone(), 3_333),
            (seller_b.clone(), 3_333),
            (seller_c.clone(), 3_334),
        ],
    );
    let deadline = s.env.ledger().timestamp() + 10_000;

    let escrow_id = s.client.create_multi_asset_escrow(
        &buyer,
        &seller_a,
        &sellers,
        &arbiter,
        &assets,
        &deadline,
        &None,
    );

    s.client.release_multi_asset_escrow(&buyer, &escrow_id);

    // Later sellers are rounded down; the first takes what is left over,
    // even though it does not hold the largest share.
    assert_eq!(s.token_a_client.balance(&seller_a), 34);
    assert_eq!(s.token_a_client.balance(&seller_b), 33);
    assert_eq!(s.token_a_client.balance(&seller_c), 33);
}

// ===========================================================================
//  refund_multi_asset_escrow
// ===========================================================================

#[test]
fn test_arbiter_can_refund_before_deadline() {
    let s = setup();
    let buyer = Address::generate(&s.env);
    let seller = Address::generate(&s.env);
    let arbiter = Address::generate(&s.env);

    s.token_a_admin.mint(&buyer, &1_000);
    s.token_b_admin.mint(&buyer, &500);
    let assets = assets_vec(&s.env, &[(s.token_a.clone(), 1_000), (s.token_b.clone(), 500)]);
    let deadline = s.env.ledger().timestamp() + 10_000;

    let escrow_id = s.client.create_multi_asset_escrow(
        &buyer,
        &seller,
        &Vec::new(&s.env),
        &arbiter,
        &assets,
        &deadline,
        &None,
    );

    s.client.refund_multi_asset_escrow(&arbiter, &escrow_id);

    assert_eq!(s.token_a_client.balance(&buyer), 1_000);
    assert_eq!(s.token_b_client.balance(&buyer), 500);
    let escrow = s.client.get_multi_asset_escrow(&escrow_id);
    assert_eq!(escrow.status, EscrowStatus::Refunded);
}

#[test]
fn test_buyer_cannot_self_refund_before_deadline() {
    let s = setup();
    let buyer = Address::generate(&s.env);
    let seller = Address::generate(&s.env);
    let arbiter = Address::generate(&s.env);

    s.token_a_admin.mint(&buyer, &1_000);
    let assets = assets_vec(&s.env, &[(s.token_a.clone(), 1_000)]);
    let deadline = s.env.ledger().timestamp() + 10_000;

    let escrow_id = s.client.create_multi_asset_escrow(
        &buyer,
        &seller,
        &Vec::new(&s.env),
        &arbiter,
        &assets,
        &deadline,
        &None,
    );

    let result = s.client.try_refund_multi_asset_escrow(&buyer, &escrow_id);
    assert!(result.is_err());
}

#[test]
fn test_buyer_can_self_refund_after_deadline() {
    let s = setup();
    let buyer = Address::generate(&s.env);
    let seller = Address::generate(&s.env);
    let arbiter = Address::generate(&s.env);

    s.token_a_admin.mint(&buyer, &1_000);
    let assets = assets_vec(&s.env, &[(s.token_a.clone(), 1_000)]);
    let deadline = s.env.ledger().timestamp() + 1_000;

    let escrow_id = s.client.create_multi_asset_escrow(
        &buyer,
        &seller,
        &Vec::new(&s.env),
        &arbiter,
        &assets,
        &deadline,
        &None,
    );

    s.env.ledger().with_mut(|l| l.timestamp = deadline + 1);
    s.client.refund_multi_asset_escrow(&buyer, &escrow_id);

    assert_eq!(s.token_a_client.balance(&buyer), 1_000);
    let escrow = s.client.get_multi_asset_escrow(&escrow_id);
    assert_eq!(escrow.status, EscrowStatus::Refunded);
}

#[test]
fn test_refund_rejects_caller_other_than_buyer_or_arbiter() {
    let s = setup();
    let buyer = Address::generate(&s.env);
    let seller = Address::generate(&s.env);
    let arbiter = Address::generate(&s.env);
    let stranger = Address::generate(&s.env);

    s.token_a_admin.mint(&buyer, &1_000);
    let assets = assets_vec(&s.env, &[(s.token_a.clone(), 1_000)]);
    let deadline = s.env.ledger().timestamp() + 10_000;

    let escrow_id = s.client.create_multi_asset_escrow(
        &buyer,
        &seller,
        &Vec::new(&s.env),
        &arbiter,
        &assets,
        &deadline,
        &None,
    );

    let result = s.client.try_refund_multi_asset_escrow(&stranger, &escrow_id);
    assert!(result.is_err());
}

// ===========================================================================
//  partial_release_multi_asset
// ===========================================================================

#[test]
fn test_partial_release_takes_same_bps_share_of_every_asset() {
    let s = setup();
    let buyer = Address::generate(&s.env);
    let seller = Address::generate(&s.env);
    let arbiter = Address::generate(&s.env);

    s.token_a_admin.mint(&buyer, &1_000);
    s.token_b_admin.mint(&buyer, &400);
    let assets = assets_vec(&s.env, &[(s.token_a.clone(), 1_000), (s.token_b.clone(), 400)]);
    let deadline = s.env.ledger().timestamp() + 10_000;

    let escrow_id = s.client.create_multi_asset_escrow(
        &buyer,
        &seller,
        &Vec::new(&s.env),
        &arbiter,
        &assets,
        &deadline,
        &None,
    );

    s.client.partial_release_multi_asset(&buyer, &escrow_id, &2_500);

    assert_eq!(s.token_a_client.balance(&seller), 250);
    assert_eq!(s.token_b_client.balance(&seller), 100);
    assert_eq!(s.token_a_client.balance(&s.client.address), 750);
    assert_eq!(s.token_b_client.balance(&s.client.address), 300);

    let escrow = s.client.get_multi_asset_escrow(&escrow_id);
    assert_eq!(escrow.status, EscrowStatus::PartiallyReleased);
    assert_eq!(escrow.assets.get(0).unwrap().amount, 750);
    assert_eq!(escrow.assets.get(1).unwrap().amount, 300);
}

#[test]
fn test_partial_release_splits_across_sellers_with_dust_to_first() {
    let s = setup();
    let buyer = Address::generate(&s.env);
    let seller_a = Address::generate(&s.env);
    let seller_b = Address::generate(&s.env);
    let arbiter = Address::generate(&s.env);

    s.token_a_admin.mint(&buyer, &1_001);
    let assets = assets_vec(&s.env, &[(s.token_a.clone(), 1_001)]);
    let sellers = sellers_vec(&s.env, &[(seller_a.clone(), 7_000), (seller_b.clone(), 3_000)]);
    let deadline = s.env.ledger().timestamp() + 10_000;

    let escrow_id = s.client.create_multi_asset_escrow(
        &buyer,
        &seller_a,
        &sellers,
        &arbiter,
        &assets,
        &deadline,
        &None,
    );

    // Released share: 1_001 * 3_333 / 10_000 = 333 (rounded down).
    // seller_b: 333 * 3_000 / 10_000 = 99; seller_a (first) absorbs the rest: 234.
    s.client.partial_release_multi_asset(&arbiter, &escrow_id, &3_333);

    assert_eq!(s.token_a_client.balance(&seller_a), 234);
    assert_eq!(s.token_a_client.balance(&seller_b), 99);
    assert_eq!(s.token_a_client.balance(&s.client.address), 668);

    let escrow = s.client.get_multi_asset_escrow(&escrow_id);
    assert_eq!(escrow.assets.get(0).unwrap().amount, 668);
    assert_eq!(escrow.status, EscrowStatus::PartiallyReleased);
}

#[test]
fn test_partial_release_then_full_release_pays_out_remainder() {
    let s = setup();
    let buyer = Address::generate(&s.env);
    let seller = Address::generate(&s.env);
    let arbiter = Address::generate(&s.env);

    s.token_a_admin.mint(&buyer, &1_000);
    let assets = assets_vec(&s.env, &[(s.token_a.clone(), 1_000)]);
    let deadline = s.env.ledger().timestamp() + 10_000;

    let escrow_id = s.client.create_multi_asset_escrow(
        &buyer,
        &seller,
        &Vec::new(&s.env),
        &arbiter,
        &assets,
        &deadline,
        &None,
    );

    s.client.partial_release_multi_asset(&buyer, &escrow_id, &5_000);
    s.client.release_multi_asset_escrow(&buyer, &escrow_id);

    assert_eq!(s.token_a_client.balance(&seller), 1_000);
    assert_eq!(s.token_a_client.balance(&s.client.address), 0);
    assert_eq!(
        s.client.get_multi_asset_escrow(&escrow_id).status,
        EscrowStatus::Released
    );
}

#[test]
fn test_partial_release_of_10000_bps_marks_escrow_released() {
    let s = setup();
    let buyer = Address::generate(&s.env);
    let seller = Address::generate(&s.env);
    let arbiter = Address::generate(&s.env);

    s.token_a_admin.mint(&buyer, &1_000);
    let assets = assets_vec(&s.env, &[(s.token_a.clone(), 1_000)]);
    let deadline = s.env.ledger().timestamp() + 10_000;

    let escrow_id = s.client.create_multi_asset_escrow(
        &buyer,
        &seller,
        &Vec::new(&s.env),
        &arbiter,
        &assets,
        &deadline,
        &None,
    );

    s.client.partial_release_multi_asset(&buyer, &escrow_id, &10_000);

    assert_eq!(s.token_a_client.balance(&seller), 1_000);
    assert_eq!(
        s.client.get_multi_asset_escrow(&escrow_id).status,
        EscrowStatus::Released
    );
}

#[test]
fn test_partial_release_rejects_out_of_range_bps() {
    let s = setup();
    let buyer = Address::generate(&s.env);
    let seller = Address::generate(&s.env);
    let arbiter = Address::generate(&s.env);

    s.token_a_admin.mint(&buyer, &1_000);
    let assets = assets_vec(&s.env, &[(s.token_a.clone(), 1_000)]);
    let deadline = s.env.ledger().timestamp() + 10_000;

    let escrow_id = s.client.create_multi_asset_escrow(
        &buyer,
        &seller,
        &Vec::new(&s.env),
        &arbiter,
        &assets,
        &deadline,
        &None,
    );

    assert!(s.client.try_partial_release_multi_asset(&buyer, &escrow_id, &0).is_err());
    assert!(s.client.try_partial_release_multi_asset(&buyer, &escrow_id, &10_001).is_err());
    assert_eq!(s.token_a_client.balance(&seller), 0);
}

#[test]
fn test_partial_release_rejects_caller_other_than_buyer_or_arbiter() {
    let s = setup();
    let buyer = Address::generate(&s.env);
    let seller = Address::generate(&s.env);
    let arbiter = Address::generate(&s.env);
    let stranger = Address::generate(&s.env);

    s.token_a_admin.mint(&buyer, &1_000);
    let assets = assets_vec(&s.env, &[(s.token_a.clone(), 1_000)]);
    let deadline = s.env.ledger().timestamp() + 10_000;

    let escrow_id = s.client.create_multi_asset_escrow(
        &buyer,
        &seller,
        &Vec::new(&s.env),
        &arbiter,
        &assets,
        &deadline,
        &None,
    );

    let result = s.client.try_partial_release_multi_asset(&stranger, &escrow_id, &2_500);
    assert!(result.is_err());
}

// ===========================================================================
//  dispute_multi_asset_escrow / resolve_multi_asset_dispute
// ===========================================================================

#[test]
fn test_arbiter_resolves_dispute_with_buyer_percent_across_all_assets() {
    let s = setup();
    let buyer = Address::generate(&s.env);
    let seller_a = Address::generate(&s.env);
    let seller_b = Address::generate(&s.env);
    let arbiter = Address::generate(&s.env);

    s.token_a_admin.mint(&buyer, &1_000);
    s.token_b_admin.mint(&buyer, &500);
    let assets = assets_vec(&s.env, &[(s.token_a.clone(), 1_000), (s.token_b.clone(), 500)]);
    let sellers = sellers_vec(&s.env, &[(seller_a.clone(), 7_000), (seller_b.clone(), 3_000)]);
    let deadline = s.env.ledger().timestamp() + 10_000;

    let escrow_id = s.client.create_multi_asset_escrow(
        &buyer,
        &seller_a,
        &sellers,
        &arbiter,
        &assets,
        &deadline,
        &None,
    );

    let reason = String::from_str(&s.env, "goods not delivered");
    s.client.dispute_multi_asset_escrow(&buyer, &escrow_id, &reason);
    assert_eq!(
        s.client.get_multi_asset_escrow(&escrow_id).status,
        EscrowStatus::Disputed
    );
    assert_eq!(s.client.get_active_dispute_count(), 1);

    let rationale = BytesN::from_array(&s.env, &[7u8; 32]);
    s.client.resolve_multi_asset_dispute(&arbiter, &escrow_id, &60, &rationale);

    // Token A: buyer 600; remaining 400 split 7:3 -> seller_a 280, seller_b 120.
    // Token B: buyer 300; remaining 200 split 7:3 -> seller_a 140, seller_b 60.
    assert_eq!(s.token_a_client.balance(&buyer), 600);
    assert_eq!(s.token_b_client.balance(&buyer), 300);
    assert_eq!(s.token_a_client.balance(&seller_a), 280);
    assert_eq!(s.token_a_client.balance(&seller_b), 120);
    assert_eq!(s.token_b_client.balance(&seller_a), 140);
    assert_eq!(s.token_b_client.balance(&seller_b), 60);
    assert_eq!(s.token_a_client.balance(&s.client.address), 0);
    assert_eq!(s.token_b_client.balance(&s.client.address), 0);

    assert_eq!(
        s.client.get_multi_asset_escrow(&escrow_id).status,
        EscrowStatus::Resolved
    );
    assert_eq!(s.client.get_active_dispute_count(), 0);
}

#[test]
fn test_dispute_rounding_gives_dust_to_first_seller() {
    let s = setup();
    let buyer = Address::generate(&s.env);
    let seller_a = Address::generate(&s.env);
    let seller_b = Address::generate(&s.env);
    let arbiter = Address::generate(&s.env);

    s.token_a_admin.mint(&buyer, &1_001);
    let assets = assets_vec(&s.env, &[(s.token_a.clone(), 1_001)]);
    let sellers = sellers_vec(&s.env, &[(seller_a.clone(), 6_000), (seller_b.clone(), 4_000)]);
    let deadline = s.env.ledger().timestamp() + 10_000;

    let escrow_id = s.client.create_multi_asset_escrow(
        &buyer,
        &seller_a,
        &sellers,
        &arbiter,
        &assets,
        &deadline,
        &None,
    );

    let reason = String::from_str(&s.env, "quality dispute");
    s.client.dispute_multi_asset_escrow(&seller_b, &escrow_id, &reason);

    // Buyer: 1_001 * 33 / 100 = 330. Pool 671: seller_b 671 * 4_000 / 10_000 = 268,
    // seller_a (first) takes the rest: 403.
    let rationale = BytesN::from_array(&s.env, &[1u8; 32]);
    s.client.resolve_multi_asset_dispute(&arbiter, &escrow_id, &33, &rationale);

    assert_eq!(s.token_a_client.balance(&buyer), 330);
    assert_eq!(s.token_a_client.balance(&seller_a), 403);
    assert_eq!(s.token_a_client.balance(&seller_b), 268);
    assert_eq!(s.token_a_client.balance(&s.client.address), 0);
}

#[test]
fn test_dispute_after_partial_release_settles_only_remaining_balance() {
    let s = setup();
    let buyer = Address::generate(&s.env);
    let seller = Address::generate(&s.env);
    let arbiter = Address::generate(&s.env);

    s.token_a_admin.mint(&buyer, &1_000);
    let assets = assets_vec(&s.env, &[(s.token_a.clone(), 1_000)]);
    let deadline = s.env.ledger().timestamp() + 10_000;

    let escrow_id = s.client.create_multi_asset_escrow(
        &buyer,
        &seller,
        &Vec::new(&s.env),
        &arbiter,
        &assets,
        &deadline,
        &None,
    );

    s.client.partial_release_multi_asset(&buyer, &escrow_id, &5_000);
    let reason = String::from_str(&s.env, "remaining work incomplete");
    s.client.dispute_multi_asset_escrow(&seller, &escrow_id, &reason);

    let rationale = BytesN::from_array(&s.env, &[2u8; 32]);
    s.client.resolve_multi_asset_dispute(&arbiter, &escrow_id, &100, &rationale);

    assert_eq!(s.token_a_client.balance(&seller), 500);
    assert_eq!(s.token_a_client.balance(&buyer), 500);
    assert_eq!(s.token_a_client.balance(&s.client.address), 0);
}

#[test]
fn test_dispute_rejects_caller_other_than_buyer_or_seller() {
    let s = setup();
    let buyer = Address::generate(&s.env);
    let seller = Address::generate(&s.env);
    let arbiter = Address::generate(&s.env);
    let stranger = Address::generate(&s.env);

    s.token_a_admin.mint(&buyer, &1_000);
    let assets = assets_vec(&s.env, &[(s.token_a.clone(), 1_000)]);
    let deadline = s.env.ledger().timestamp() + 10_000;

    let escrow_id = s.client.create_multi_asset_escrow(
        &buyer,
        &seller,
        &Vec::new(&s.env),
        &arbiter,
        &assets,
        &deadline,
        &None,
    );

    let reason = String::from_str(&s.env, "not mine");
    let result = s.client.try_dispute_multi_asset_escrow(&stranger, &escrow_id, &reason);
    assert!(result.is_err());
}

#[test]
fn test_disputed_escrow_blocks_release_and_partial_release() {
    let s = setup();
    let buyer = Address::generate(&s.env);
    let seller = Address::generate(&s.env);
    let arbiter = Address::generate(&s.env);

    s.token_a_admin.mint(&buyer, &1_000);
    let assets = assets_vec(&s.env, &[(s.token_a.clone(), 1_000)]);
    let deadline = s.env.ledger().timestamp() + 10_000;

    let escrow_id = s.client.create_multi_asset_escrow(
        &buyer,
        &seller,
        &Vec::new(&s.env),
        &arbiter,
        &assets,
        &deadline,
        &None,
    );

    let reason = String::from_str(&s.env, "dispute");
    s.client.dispute_multi_asset_escrow(&buyer, &escrow_id, &reason);

    assert!(s.client.try_release_multi_asset_escrow(&buyer, &escrow_id).is_err());
    assert!(s.client.try_partial_release_multi_asset(&buyer, &escrow_id, &2_500).is_err());
    assert!(s.client.try_dispute_multi_asset_escrow(&buyer, &escrow_id, &reason).is_err());
    assert_eq!(s.token_a_client.balance(&seller), 0);
}

#[test]
fn test_resolve_rejects_non_arbiter_and_non_disputed_escrow() {
    let s = setup();
    let buyer = Address::generate(&s.env);
    let seller = Address::generate(&s.env);
    let arbiter = Address::generate(&s.env);

    s.token_a_admin.mint(&buyer, &1_000);
    let assets = assets_vec(&s.env, &[(s.token_a.clone(), 1_000)]);
    let deadline = s.env.ledger().timestamp() + 10_000;

    let escrow_id = s.client.create_multi_asset_escrow(
        &buyer,
        &seller,
        &Vec::new(&s.env),
        &arbiter,
        &assets,
        &deadline,
        &None,
    );

    let rationale = BytesN::from_array(&s.env, &[3u8; 32]);
    // Not disputed yet.
    assert!(s
        .client
        .try_resolve_multi_asset_dispute(&arbiter, &escrow_id, &50, &rationale)
        .is_err());

    let reason = String::from_str(&s.env, "dispute");
    s.client.dispute_multi_asset_escrow(&buyer, &escrow_id, &reason);

    // Disputed, but caller is not the arbiter.
    assert!(s
        .client
        .try_resolve_multi_asset_dispute(&buyer, &escrow_id, &50, &rationale)
        .is_err());
    // buyer_percent above 100 is rejected.
    assert!(s
        .client
        .try_resolve_multi_asset_dispute(&arbiter, &escrow_id, &101, &rationale)
        .is_err());
    assert_eq!(s.token_a_client.balance(&s.client.address), 1_000);
}
