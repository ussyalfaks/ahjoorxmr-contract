#![cfg(test)]
use super::*;
use soroban_sdk::token::StellarAssetClient as TokenAdminClient;
use soroban_sdk::{testutils::Address as _, Address, Env};

// ---------------------------------------------------------------------------
//  #1256: Buyer-required minimum seller rating
// ---------------------------------------------------------------------------

struct Setup<'a> {
    env: Env,
    client: AhjoorEscrowContractClient<'a>,
    token: Address,
    buyer: Address,
    seller: Address,
    arbiter: Address,
}

fn setup<'a>() -> Setup<'a> {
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
    let token = env.register_stellar_asset_contract(token_admin.clone());
    TokenAdminClient::new(&env, &token).mint(&buyer, &1_000_000);

    Setup {
        env,
        client,
        token,
        buyer,
        seller,
        arbiter,
    }
}

impl<'a> Setup<'a> {
    fn create_with_min(&self, min_seller_rating: Option<u32>, allow_unrated_sellers: bool) -> u32 {
        self.client.create_escrow_with_min_rating(
            &self.buyer,
            &self.seller,
            &self.arbiter,
            &1000,
            &self.token,
            &(self.env.ledger().timestamp() + 10_000),
            &None,
            &soroban_sdk::vec![&self.env, (self.seller.clone(), 10_000u32)],
            &min_seller_rating,
            &allow_unrated_sellers,
        )
    }

    /// Completes a released escrow between buyer and seller and has the buyer rate the seller.
    fn rate_seller(&self, rating: u32) {
        let escrow_id = self.create_with_min(None, true);
        self.client.release_escrow(&self.buyer, &escrow_id);
        self.client.submit_rating(&self.buyer, &escrow_id, &rating, &None);
    }
}

#[test]
fn test_get_party_rating_unrated_returns_zero() {
    let s = setup();
    assert_eq!(s.client.get_party_rating(&s.seller), (0, 0));
}

#[test]
fn test_get_party_rating_returns_average_and_count() {
    let s = setup();
    s.rate_seller(5);
    s.rate_seller(4);
    // avg = 9 / 2 = 4.5 → 450 (x100), count = 2
    assert_eq!(s.client.get_party_rating(&s.seller), (450, 2));
}

#[test]
fn test_no_min_rating_creates_escrow_for_unrated_seller() {
    let s = setup();
    let escrow_id = s.create_with_min(None, false);
    assert!(escrow_id > 0);
}

#[test]
fn test_rated_seller_above_threshold_allows_creation() {
    let s = setup();
    s.rate_seller(5);
    s.rate_seller(4);
    // avg 4.5 ≥ min 4
    let escrow_id = s.create_with_min(Some(4), false);
    assert!(escrow_id > 0);
}

#[test]
fn test_rated_seller_exactly_at_threshold_allows_creation() {
    let s = setup();
    s.rate_seller(4);
    // avg 4.0 == min 4
    let escrow_id = s.create_with_min(Some(4), false);
    assert!(escrow_id > 0);
}

#[test]
fn test_rated_seller_below_threshold_is_rejected() {
    let s = setup();
    s.rate_seller(3);
    // avg 3.0 < min 4
    let result = s.client.try_create_escrow_with_min_rating(
        &s.buyer,
        &s.seller,
        &s.arbiter,
        &1000,
        &s.token,
        &(s.env.ledger().timestamp() + 10_000),
        &None,
        &soroban_sdk::vec![&s.env, (s.seller.clone(), 10_000u32)],
        &Some(4),
        &true,
    );
    assert_eq!(
        result.unwrap_err().unwrap(),
        EscrowErrorExt7::SellerRatingBelowMinimum.into()
    );
}

#[test]
fn test_rated_seller_just_below_threshold_is_rejected() {
    let s = setup();
    s.rate_seller(5);
    s.rate_seller(3);
    // avg 4.0 (400) < min 5 (500)
    let result = s.client.try_create_escrow_with_min_rating(
        &s.buyer,
        &s.seller,
        &s.arbiter,
        &1000,
        &s.token,
        &(s.env.ledger().timestamp() + 10_000),
        &None,
        &soroban_sdk::vec![&s.env, (s.seller.clone(), 10_000u32)],
        &Some(5),
        &true,
    );
    assert_eq!(
        result.unwrap_err().unwrap(),
        EscrowErrorExt7::SellerRatingBelowMinimum.into()
    );
}

#[test]
fn test_unrated_seller_blocked_when_not_allowed() {
    let s = setup();
    let result = s.client.try_create_escrow_with_min_rating(
        &s.buyer,
        &s.seller,
        &s.arbiter,
        &1000,
        &s.token,
        &(s.env.ledger().timestamp() + 10_000),
        &None,
        &soroban_sdk::vec![&s.env, (s.seller.clone(), 10_000u32)],
        &Some(4),
        &false,
    );
    assert_eq!(
        result.unwrap_err().unwrap(),
        EscrowErrorExt7::UnratedSellerNotAllowed.into()
    );
}

#[test]
fn test_unrated_seller_allowed_when_configured() {
    let s = setup();
    let escrow_id = s.create_with_min(Some(4), true);
    assert!(escrow_id > 0);
}

#[test]
fn test_invalid_min_rating_is_rejected() {
    let s = setup();
    for bad in [0u32, 6u32] {
        let result = s.client.try_create_escrow_with_min_rating(
            &s.buyer,
            &s.seller,
            &s.arbiter,
            &1000,
            &s.token,
            &(s.env.ledger().timestamp() + 10_000),
            &None,
            &soroban_sdk::vec![&s.env, (s.seller.clone(), 10_000u32)],
            &Some(bad),
            &true,
        );
        assert_eq!(
            result.unwrap_err().unwrap(),
            EscrowErrorExt4::RatingMustBeBetween1And5.into()
        );
    }
}
