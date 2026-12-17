#![cfg(test)]
use super::*;
use ahjoor_common::reputation::{ReputationRegistryContract, ReputationRegistryContractClient};
use soroban_sdk::token::Client as TokenClient;
use soroban_sdk::token::StellarAssetClient as TokenAdminClient;
use soroban_sdk::{testutils::Address as _, Address, Env, Vec};

/// Protocol fee used by every test: 100 bps (1%).
const FEE_BPS: u32 = 100;

struct TestSetup<'a> {
    env: Env,
    client: AhjoorEscrowContractClient<'a>,
    admin: Address,
    token_addr: Address,
    token_client: TokenClient<'a>,
    registry: ReputationRegistryContractClient<'a>,
    registry_admin: Address,
    source: Address,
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
    let token_addr = env
        .register_stellar_asset_contract_v2(admin.clone())
        .address();
    let token_client = TokenClient::new(&env, &token_addr);
    let token_admin_client = TokenAdminClient::new(&env, &token_addr);

    client.initialize(&admin);
    client.add_allowed_token(&admin, &token_addr);

    let registry_id = env.register(ReputationRegistryContract, ());
    let registry = ReputationRegistryContractClient::new(&env, &registry_id);
    let registry_admin = Address::generate(&env);
    registry.initialize(&registry_admin);
    let source = Address::generate(&env);
    registry.allow_source(&registry_admin, &source, &1);

    let buyer = Address::generate(&env);
    let seller = Address::generate(&env);
    let arbiter = Address::generate(&env);
    let sponsor = Address::generate(&env);
    token_admin_client.mint(&buyer, &100_000);
    token_admin_client.mint(&sponsor, &100_000);

    client.update_protocol_fee(&admin, &FEE_BPS, &Address::generate(&env));

    TestSetup {
        env,
        client,
        admin,
        token_addr,
        token_client,
        registry,
        registry_admin,
        source,
        buyer,
        seller,
        arbiter,
        sponsor,
    }
}

/// Configure the three tiers used by the threshold tests:
/// >= 6_000 → 10 bps, >= 8_000 → 25 bps, >= 9_500 → 50 bps.
fn configure_tiers(s: &TestSetup) {
    let mut tiers = Vec::new(&s.env);
    tiers.push_back(RepFeeDiscountTier { min_score: 6_000, discount_bps: 10 });
    tiers.push_back(RepFeeDiscountTier { min_score: 8_000, discount_bps: 25 });
    tiers.push_back(RepFeeDiscountTier { min_score: 9_500, discount_bps: 50 });
    s.client.set_reputation_fee_discount_tiers(&s.admin, &tiers);
    s.client.set_reputation_registry(&s.admin, &Some(s.registry.address.clone()));
}

fn report_buyer_score(s: &TestSetup, score: u32) {
    s.registry.report_signal(&s.source, &s.buyer, &0, &score);
}

fn create_escrow(s: &TestSetup) -> u32 {
    let deadline = s.env.ledger().timestamp() + 1_000;
    s.client.create_escrow(
        &s.buyer,
        &s.seller,
        &s.arbiter,
        &10_000,
        &s.token_addr,
        &deadline,
        &None,
        &Vec::new(&s.env),
        &false,
        &0u32,
    )
}

/// Sponsoring reveals the protocol fee the escrow is charged: 1% of 10_000 = 100.
fn sponsored_fee(s: &TestSetup, escrow_id: u32) -> i128 {
    s.client.sponsor_escrow_fee(&s.sponsor, &escrow_id)
}

#[test]
fn test_no_registry_charges_full_fee() {
    let s = setup();
    let escrow_id = create_escrow(&s);

    assert_eq!(s.client.get_escrow_fee_discount_bps(&escrow_id), 0);
    assert_eq!(sponsored_fee(&s, escrow_id), 100);
}

#[test]
fn test_registry_without_tiers_charges_full_fee() {
    let s = setup();
    s.client.set_reputation_registry(&s.admin, &Some(s.registry.address.clone()));
    report_buyer_score(&s, 10_000);
    let escrow_id = create_escrow(&s);

    assert_eq!(s.client.get_escrow_fee_discount_bps(&escrow_id), 0);
    assert_eq!(sponsored_fee(&s, escrow_id), 100);
}

#[test]
fn test_buyer_without_combined_score_charges_full_fee() {
    let s = setup();
    configure_tiers(&s);
    let escrow_id = create_escrow(&s);

    assert_eq!(s.client.get_escrow_fee_discount_bps(&escrow_id), 0);
    assert_eq!(sponsored_fee(&s, escrow_id), 100);
}

#[test]
fn test_unreachable_registry_falls_back_to_full_fee() {
    let s = setup();
    let mut tiers = Vec::new(&s.env);
    tiers.push_back(RepFeeDiscountTier { min_score: 0, discount_bps: 50 });
    s.client.set_reputation_fee_discount_tiers(&s.admin, &tiers);
    // An address with no registry contract behind it.
    s.client
        .set_reputation_registry(&s.admin, &Some(Address::generate(&s.env)));
    let escrow_id = create_escrow(&s);

    assert_eq!(s.client.get_escrow_fee_discount_bps(&escrow_id), 0);
    assert_eq!(sponsored_fee(&s, escrow_id), 100);
}

#[test]
fn test_below_first_threshold_charges_full_fee() {
    let s = setup();
    configure_tiers(&s);
    report_buyer_score(&s, 5_999);
    let escrow_id = create_escrow(&s);

    assert_eq!(s.client.get_escrow_fee_discount_bps(&escrow_id), 0);
    assert_eq!(sponsored_fee(&s, escrow_id), 100);
}

#[test]
fn test_at_first_threshold_gets_first_tier() {
    let s = setup();
    configure_tiers(&s);
    report_buyer_score(&s, 6_000);
    let escrow_id = create_escrow(&s);

    assert_eq!(s.client.get_escrow_fee_discount_bps(&escrow_id), 10);
    assert_eq!(sponsored_fee(&s, escrow_id), 90);
}

#[test]
fn test_just_below_second_threshold_keeps_first_tier() {
    let s = setup();
    configure_tiers(&s);
    report_buyer_score(&s, 7_999);
    let escrow_id = create_escrow(&s);

    assert_eq!(s.client.get_escrow_fee_discount_bps(&escrow_id), 10);
    assert_eq!(sponsored_fee(&s, escrow_id), 90);
}

#[test]
fn test_at_second_threshold_gets_second_tier() {
    let s = setup();
    configure_tiers(&s);
    report_buyer_score(&s, 8_000);
    let escrow_id = create_escrow(&s);

    assert_eq!(s.client.get_escrow_fee_discount_bps(&escrow_id), 25);
    assert_eq!(sponsored_fee(&s, escrow_id), 75);
}

#[test]
fn test_just_below_top_threshold_keeps_second_tier() {
    let s = setup();
    configure_tiers(&s);
    report_buyer_score(&s, 9_499);
    let escrow_id = create_escrow(&s);

    assert_eq!(s.client.get_escrow_fee_discount_bps(&escrow_id), 25);
    assert_eq!(sponsored_fee(&s, escrow_id), 75);
}

#[test]
fn test_at_top_threshold_gets_top_tier() {
    let s = setup();
    configure_tiers(&s);
    report_buyer_score(&s, 9_500);
    let escrow_id = create_escrow(&s);

    assert_eq!(s.client.get_escrow_fee_discount_bps(&escrow_id), 50);
    assert_eq!(sponsored_fee(&s, escrow_id), 50);
}

#[test]
fn test_max_score_gets_top_tier() {
    let s = setup();
    configure_tiers(&s);
    report_buyer_score(&s, 10_000);
    let escrow_id = create_escrow(&s);

    assert_eq!(s.client.get_escrow_fee_discount_bps(&escrow_id), 50);
    assert_eq!(sponsored_fee(&s, escrow_id), 50);
}

#[test]
fn test_discount_is_locked_at_creation() {
    let s = setup();
    configure_tiers(&s);
    let escrow_id = create_escrow(&s);

    // Score rises after the escrow was created; its discount does not change.
    report_buyer_score(&s, 10_000);

    assert_eq!(s.client.get_escrow_fee_discount_bps(&escrow_id), 0);
    assert_eq!(sponsored_fee(&s, escrow_id), 100);
}

#[test]
fn test_discounted_fee_is_taken_on_release() {
    let s = setup();
    configure_tiers(&s);
    report_buyer_score(&s, 8_000);
    let escrow_id = create_escrow(&s);
    sponsored_fee(&s, escrow_id);

    s.client.release_escrow(&s.buyer, &escrow_id);

    assert_eq!(s.client.get_accrued_fees(&s.token_addr), 75);
    assert_eq!(s.token_client.balance(&s.seller), 10_000);
}

#[test]
fn test_admin_can_clear_registry() {
    let s = setup();
    configure_tiers(&s);
    s.client.set_reputation_registry(&s.admin, &None);
    report_buyer_score(&s, 10_000);
    let escrow_id = create_escrow(&s);

    assert_eq!(s.client.get_reputation_registry(), None);
    assert_eq!(s.client.get_escrow_fee_discount_bps(&escrow_id), 0);
}

#[test]
fn test_tiers_round_trip() {
    let s = setup();
    configure_tiers(&s);
    let tiers = s.client.get_reputation_fee_discount_tiers();
    assert_eq!(tiers.len(), 3);
    assert_eq!(tiers.get(2).unwrap().min_score, 9_500);
    assert_eq!(tiers.get(2).unwrap().discount_bps, 50);
}

#[test]
fn test_non_admin_cannot_configure_discounts() {
    let s = setup();
    let stranger = Address::generate(&s.env);
    let tiers: Vec<RepFeeDiscountTier> = Vec::new(&s.env);
    assert!(s
        .client
        .try_set_reputation_fee_discount_tiers(&stranger, &tiers)
        .is_err());
    assert!(s
        .client
        .try_set_reputation_registry(&stranger, &None)
        .is_err());
}

#[test]
fn test_score_above_registry_maximum_rejected() {
    let s = setup();
    let mut tiers = Vec::new(&s.env);
    tiers.push_back(RepFeeDiscountTier { min_score: 10_001, discount_bps: 10 });
    assert!(s
        .client
        .try_set_reputation_fee_discount_tiers(&s.admin, &tiers)
        .is_err());
}

#[test]
fn test_discount_above_100_percent_rejected() {
    let s = setup();
    let mut tiers = Vec::new(&s.env);
    tiers.push_back(RepFeeDiscountTier { min_score: 0, discount_bps: 10_001 });
    assert!(s
        .client
        .try_set_reputation_fee_discount_tiers(&s.admin, &tiers)
        .is_err());
}
