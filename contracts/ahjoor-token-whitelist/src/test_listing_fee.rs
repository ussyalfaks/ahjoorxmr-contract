#![cfg(test)]
//! #1299: non-refundable listing application fee routed to the treasury.
use crate::{
    Error, ListingFeeConfig, ProposalStatus, TokenWhitelistContract, TokenWhitelistContractClient,
};
use soroban_sdk::token::{Client as TokenClient, StellarAssetClient as TokenAdminClient};
use soroban_sdk::{
    testutils::{Address as _, Events, Ledger},
    Address, BytesN, Env, IntoVal, Symbol, Val, Vec,
};

const FEE: i128 = 250;

struct Setup<'a> {
    env: Env,
    admin: Address,
    client: TokenWhitelistContractClient<'a>,
    gov_token: Address,
    fee_token: Address,
    treasury: Address,
}

fn setup<'a>() -> Setup<'a> {
    let env = Env::default();
    env.mock_all_auths();

    let admin = Address::generate(&env);
    let contract_id = env.register(TokenWhitelistContract, ());
    let client = TokenWhitelistContractClient::new(&env, &contract_id);
    client.initialize(&admin);

    let gov_token = env
        .register_stellar_asset_contract_v2(admin.clone())
        .address();
    client.set_governance_token(&admin, &gov_token);
    client.set_min_proposal_stake(&admin, &100i128);
    client.set_voting_window_ledgers(&admin, &100u32);
    client.set_enactment_delay_ledgers(&admin, &50u32);
    client.set_quorum_bps(&admin, &5_000u32);

    let fee_token = env
        .register_stellar_asset_contract_v2(admin.clone())
        .address();
    let treasury = Address::generate(&env);

    Setup {
        env,
        admin,
        client,
        gov_token,
        fee_token,
        treasury,
    }
}

/// A proposer holding the governance stake and `fee_balance` fee tokens.
fn staked_proposer(s: &Setup, fee_balance: i128) -> Address {
    let proposer = Address::generate(&s.env);
    TokenAdminClient::new(&s.env, &s.gov_token).mint(&proposer, &100);
    if fee_balance > 0 {
        TokenAdminClient::new(&s.env, &s.fee_token).mint(&proposer, &fee_balance);
    }
    proposer
}

fn fee_balance(s: &Setup, who: &Address) -> i128 {
    TokenClient::new(&s.env, &s.fee_token).balance(who)
}

fn rationale(env: &Env) -> BytesN<32> {
    BytesN::from_array(env, &[7u8; 32])
}

fn propose(s: &Setup, proposer: &Address) -> u32 {
    s.client
        .propose_token_listing(proposer, &Address::generate(&s.env), &rationale(&s.env))
}

fn set_fee(s: &Setup, curators_exempt: bool) {
    s.client
        .set_listing_fee(&s.admin, &s.fee_token, &FEE, &s.treasury, &curators_exempt);
}

fn has_event(env: &Env, topics: Vec<Val>) -> bool {
    env.events().all().iter().any(|e| e.1 == topics)
}

// ── Configuration ─────────────────────────────────────────────────────────────

#[test]
fn no_fee_is_charged_by_default() {
    let s = setup();
    assert_eq!(s.client.get_listing_fee(), None);
    let proposer = staked_proposer(&s, 1_000);
    propose(&s, &proposer);
    assert_eq!(fee_balance(&s, &proposer), 1_000);
    assert_eq!(fee_balance(&s, &s.treasury), 0);
}

#[test]
fn admin_sets_and_reads_fee_config() {
    let s = setup();
    set_fee(&s, true);
    let expected: Vec<Val> = (Symbol::new(&s.env, "listing_fee_set"),).into_val(&s.env);
    assert!(has_event(&s.env, expected));
    assert_eq!(
        s.client.get_listing_fee(),
        Some(ListingFeeConfig {
            token: s.fee_token.clone(),
            amount: FEE,
            treasury: s.treasury.clone(),
            curators_exempt: true,
        })
    );
}

#[test]
fn fee_amount_and_token_can_be_changed() {
    let s = setup();
    set_fee(&s, false);
    let other_token = s
        .env
        .register_stellar_asset_contract_v2(s.admin.clone())
        .address();
    s.client
        .set_listing_fee(&s.admin, &other_token, &40, &s.treasury, &false);
    let cfg = s.client.get_listing_fee().unwrap();
    assert_eq!(cfg.token, other_token);
    assert_eq!(cfg.amount, 40);

    let proposer = staked_proposer(&s, 0);
    TokenAdminClient::new(&s.env, &other_token).mint(&proposer, &40);
    propose(&s, &proposer);
    assert_eq!(
        TokenClient::new(&s.env, &other_token).balance(&s.treasury),
        40
    );
    assert_eq!(TokenClient::new(&s.env, &other_token).balance(&proposer), 0);
}

#[test]
fn zero_or_negative_fee_is_rejected() {
    let s = setup();
    for amount in [0i128, -5] {
        let res =
            s.client
                .try_set_listing_fee(&s.admin, &s.fee_token, &amount, &s.treasury, &false);
        assert_eq!(res, Err(Ok(Error::InvalidListingFee.into())));
    }
}

#[test]
fn treasury_cannot_be_the_whitelist_contract() {
    let s = setup();
    let res = s
        .client
        .try_set_listing_fee(&s.admin, &s.fee_token, &FEE, &s.client.address, &false);
    assert_eq!(res, Err(Ok(Error::InvalidListingFee.into())));
}

#[test]
#[should_panic(expected = "Unauthorized: caller is not admin")]
fn non_admin_cannot_set_fee() {
    let s = setup();
    let stranger = Address::generate(&s.env);
    s.client
        .set_listing_fee(&stranger, &s.fee_token, &FEE, &s.treasury, &false);
}

#[test]
#[should_panic(expected = "Unauthorized: caller is not admin")]
fn non_admin_cannot_clear_fee() {
    let s = setup();
    set_fee(&s, false);
    s.client.clear_listing_fee(&Address::generate(&s.env));
}

#[test]
fn clearing_the_fee_stops_charging() {
    let s = setup();
    set_fee(&s, false);
    s.client.clear_listing_fee(&s.admin);
    assert_eq!(s.client.get_listing_fee(), None);
    let proposer = staked_proposer(&s, 1_000);
    propose(&s, &proposer);
    assert_eq!(fee_balance(&s, &proposer), 1_000);
    assert_eq!(fee_balance(&s, &s.treasury), 0);
}

// ── Collection ────────────────────────────────────────────────────────────────

#[test]
fn propose_forwards_fee_to_treasury() {
    let s = setup();
    set_fee(&s, false);
    let proposer = staked_proposer(&s, 1_000);
    let id = propose(&s, &proposer);
    let expected: Vec<Val> = (Symbol::new(&s.env, "listing_fee_collected"), id).into_val(&s.env);
    assert!(has_event(&s.env, expected));

    assert_eq!(fee_balance(&s, &proposer), 1_000 - FEE);
    assert_eq!(fee_balance(&s, &s.treasury), FEE);
    // Nothing is held by the whitelist contract itself.
    assert_eq!(fee_balance(&s, &s.client.address), 0);
}

#[test]
fn every_proposal_pays_the_fee() {
    let s = setup();
    set_fee(&s, false);
    let proposer = staked_proposer(&s, 1_000);
    propose(&s, &proposer);
    propose(&s, &proposer);
    propose(&s, &proposer);
    assert_eq!(fee_balance(&s, &s.treasury), 3 * FEE);
    assert_eq!(fee_balance(&s, &proposer), 1_000 - 3 * FEE);
}

#[test]
fn proposer_without_fee_balance_cannot_propose() {
    let s = setup();
    set_fee(&s, false);
    let proposer = staked_proposer(&s, FEE - 1);
    let res = s.client.try_propose_token_listing(
        &proposer,
        &Address::generate(&s.env),
        &rationale(&s.env),
    );
    assert!(res.is_err());
    // The failed call opened no proposal and moved no funds.
    assert_eq!(s.client.get_proposal_counter(), 0);
    assert_eq!(fee_balance(&s, &proposer), FEE - 1);
    assert_eq!(fee_balance(&s, &s.treasury), 0);
}

#[test]
#[should_panic(expected = "InsufficientProposerStake")]
fn fee_does_not_replace_the_stake_requirement() {
    let s = setup();
    set_fee(&s, false);
    // Enough fee tokens but no governance stake.
    let proposer = Address::generate(&s.env);
    TokenAdminClient::new(&s.env, &s.fee_token).mint(&proposer, &1_000);
    propose(&s, &proposer);
}

#[test]
fn fee_is_not_refunded_when_proposal_fails_or_is_vetoed() {
    let s = setup();
    set_fee(&s, false);
    let proposer = staked_proposer(&s, 1_000);
    let failed = propose(&s, &proposer);
    let vetoed = propose(&s, &proposer);

    s.client
        .veto_listing_proposal(&s.admin, &vetoed, &rationale(&s.env));
    s.env.ledger().with_mut(|l| l.sequence_number += 101);
    s.client.finalise_listing_proposal(&failed); // no votes => Failed

    assert_eq!(
        s.client.get_listing_proposal(&failed).status,
        ProposalStatus::Failed
    );
    assert_eq!(
        s.client.get_listing_proposal(&vetoed).status,
        ProposalStatus::Vetoed
    );
    assert_eq!(fee_balance(&s, &s.treasury), 2 * FEE);
    assert_eq!(fee_balance(&s, &proposer), 1_000 - 2 * FEE);
}

// ── Curators ──────────────────────────────────────────────────────────────────

#[test]
fn exempt_curator_pays_no_fee() {
    let s = setup();
    set_fee(&s, true);
    let curator = Address::generate(&s.env);
    s.client.add_curator(&s.admin, &curator);

    // Curator holds neither the stake nor any fee tokens.
    let id = propose(&s, &curator);
    assert_eq!(s.client.get_listing_proposal(&id).proposer, curator);
    assert_eq!(fee_balance(&s, &s.treasury), 0);

    // Non-curators still pay while curators are exempt.
    let proposer = staked_proposer(&s, 1_000);
    propose(&s, &proposer);
    assert_eq!(fee_balance(&s, &s.treasury), FEE);
}

#[test]
fn curator_pays_fee_when_not_exempt() {
    let s = setup();
    set_fee(&s, false);
    let curator = Address::generate(&s.env);
    s.client.add_curator(&s.admin, &curator);
    TokenAdminClient::new(&s.env, &s.fee_token).mint(&curator, &FEE);

    propose(&s, &curator);
    assert_eq!(fee_balance(&s, &curator), 0);
    assert_eq!(fee_balance(&s, &s.treasury), FEE);
}

#[test]
fn non_exempt_curator_without_fee_balance_cannot_propose() {
    let s = setup();
    set_fee(&s, false);
    let curator = Address::generate(&s.env);
    s.client.add_curator(&s.admin, &curator);
    let res = s.client.try_propose_token_listing(
        &curator,
        &Address::generate(&s.env),
        &rationale(&s.env),
    );
    assert!(res.is_err());
    assert_eq!(s.client.get_curator_open_proposals(&curator), 0);
}
