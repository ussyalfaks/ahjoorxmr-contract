#![cfg(test)]
//! #1301: auto-suspension of pegged tokens that lose their peg.
use crate::peg::{PegPriceData, DEPEG_SUSPENSION_EXPIRY};
use crate::{
    Error, PegConfig, SuspensionActor, TokenWhitelistContract, TokenWhitelistContractClient,
};
use soroban_sdk::{
    contract, contractimpl, contracttype,
    testutils::{Address as _, Events, Ledger},
    Address, BytesN, Env, IntoVal, Symbol, Val, Vec,
};

/// 1.0 in the Reflector 10^7 price scale.
const ONE: i128 = 10_000_000;
const MAX_BPS: u32 = 100; // 1%
const MAX_AGE: u64 = 600;
const NOW: u64 = 1_000_000;

// ── Mock oracle ───────────────────────────────────────────────────────────────

#[contracttype]
#[derive(Clone)]
enum MockOracleKey {
    Price,
    Broken,
}

#[contract]
pub struct MockOracle;

#[contractimpl]
impl MockOracle {
    pub fn set_price(env: Env, price: Option<PegPriceData>) {
        match price {
            Some(p) => env.storage().instance().set(&MockOracleKey::Price, &p),
            None => env.storage().instance().remove(&MockOracleKey::Price),
        }
    }

    pub fn set_broken(env: Env, broken: bool) {
        env.storage()
            .instance()
            .set(&MockOracleKey::Broken, &broken);
    }

    pub fn lastprice(env: Env, _base: Address, _quote: Address) -> Option<PegPriceData> {
        if env
            .storage()
            .instance()
            .get(&MockOracleKey::Broken)
            .unwrap_or(false)
        {
            panic!("oracle down");
        }
        env.storage().instance().get(&MockOracleKey::Price)
    }
}

// ── Setup ─────────────────────────────────────────────────────────────────────

struct Setup<'a> {
    env: Env,
    client: TokenWhitelistContractClient<'a>,
    oracle: MockOracleClient<'a>,
    admin: Address,
    token: Address,
    quote: Address,
}

/// A whitelisted token pegged to 1.0 with a 1% limit; the oracle reports 1.0.
fn setup<'a>() -> Setup<'a> {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().with_mut(|l| l.timestamp = NOW);

    let contract_id = env.register(TokenWhitelistContract, ());
    let client = TokenWhitelistContractClient::new(&env, &contract_id);
    let admin = Address::generate(&env);
    client.initialize(&admin);

    let oracle_id = env.register(MockOracle, ());
    let oracle = MockOracleClient::new(&env, &oracle_id);

    let token = Address::generate(&env);
    let quote = Address::generate(&env);
    client.add_token(&admin, &token);
    client.set_token_peg(&admin, &token, &oracle_id, &quote, &ONE, &MAX_BPS, &MAX_AGE);

    let s = Setup {
        env,
        client,
        oracle,
        admin,
        token,
        quote,
    };
    set_price(&s, ONE);
    s
}

fn set_price(s: &Setup, price: i128) {
    set_price_at(s, price, s.env.ledger().timestamp());
}

fn set_price_at(s: &Setup, price: i128, timestamp: u64) {
    s.oracle.set_price(&Some(PegPriceData { price, timestamp }));
}

fn advance_ledgers(env: &Env, ledgers: u32) {
    env.ledger().with_mut(|l| l.sequence_number += ledgers);
}

fn has_event(env: &Env, topics: Vec<Val>) -> bool {
    env.events().all().iter().any(|e| e.1 == topics)
}

// ── Configuration ─────────────────────────────────────────────────────────────

#[test]
fn admin_marks_token_as_pegged() {
    let s = setup();
    assert_eq!(
        s.client.get_token_peg(&s.token),
        Some(PegConfig {
            oracle: s.oracle.address.clone(),
            quote: s.quote.clone(),
            target_price: ONE,
            max_deviation_bps: MAX_BPS,
            max_price_age_secs: MAX_AGE,
        })
    );
    assert_eq!(s.client.get_token_peg(&Address::generate(&s.env)), None);
}

#[test]
fn set_token_peg_emits_event() {
    let s = setup();
    s.client.set_token_peg(
        &s.admin,
        &s.token,
        &s.oracle.address,
        &s.quote,
        &ONE,
        &50,
        &MAX_AGE,
    );
    let expected: Vec<Val> =
        (Symbol::new(&s.env, "token_peg_set"), s.token.clone()).into_val(&s.env);
    assert!(has_event(&s.env, expected));
    assert_eq!(
        s.client.get_token_peg(&s.token).unwrap().max_deviation_bps,
        50
    );
}

#[test]
fn invalid_peg_configs_are_rejected() {
    let s = setup();
    let cases: [(i128, u32, u64); 5] = [
        (0, MAX_BPS, MAX_AGE),  // zero target
        (-1, MAX_BPS, MAX_AGE), // negative target
        (ONE, 0, MAX_AGE),      // zero deviation
        (ONE, 10_001, MAX_AGE), // deviation above 100%
        (ONE, MAX_BPS, 0),      // no staleness bound
    ];
    for (target, bps, age) in cases {
        let res = s.client.try_set_token_peg(
            &s.admin,
            &s.token,
            &s.oracle.address,
            &s.quote,
            &target,
            &bps,
            &age,
        );
        assert_eq!(res, Err(Ok(Error::InvalidPegConfig.into())));
    }
}

#[test]
fn only_whitelisted_tokens_can_be_pegged() {
    let s = setup();
    let unlisted = Address::generate(&s.env);
    let res = s.client.try_set_token_peg(
        &s.admin,
        &unlisted,
        &s.oracle.address,
        &s.quote,
        &ONE,
        &MAX_BPS,
        &MAX_AGE,
    );
    assert_eq!(res, Err(Ok(Error::TokenNotWhitelisted.into())));
}

#[test]
#[should_panic(expected = "Unauthorized: caller is not admin")]
fn non_admin_cannot_set_peg() {
    let s = setup();
    let stranger = Address::generate(&s.env);
    s.client.set_token_peg(
        &stranger,
        &s.token,
        &s.oracle.address,
        &s.quote,
        &ONE,
        &MAX_BPS,
        &MAX_AGE,
    );
}

#[test]
fn removing_the_peg_stops_monitoring() {
    let s = setup();
    s.client.remove_token_peg(&s.admin, &s.token);
    assert_eq!(s.client.get_token_peg(&s.token), None);
    set_price(&s, ONE / 2);
    assert_eq!(
        s.client.try_check_peg(&s.token),
        Err(Ok(Error::TokenNotPegged.into()))
    );
    assert!(s.client.is_token_allowed(&s.token));
    assert_eq!(
        s.client.try_remove_token_peg(&s.admin, &s.token),
        Err(Ok(Error::TokenNotPegged.into()))
    );
}

// ── Checks within the peg ─────────────────────────────────────────────────────

#[test]
fn price_within_peg_leaves_token_allowed() {
    let s = setup();
    for price in [ONE, ONE + ONE / 200, ONE - ONE / 200] {
        set_price(&s, price);
        assert!(!s.client.check_peg(&s.token));
    }
    assert!(s.client.is_token_allowed(&s.token));
    assert!(s.client.get_token_suspension(&s.token).is_none());
}

#[test]
fn deviation_exactly_at_limit_is_not_a_depeg() {
    let s = setup();
    // 1% of 1.0 above and below the target.
    set_price(&s, ONE + ONE / 100);
    assert!(!s.client.check_peg(&s.token));
    set_price(&s, ONE - ONE / 100);
    assert!(!s.client.check_peg(&s.token));
    assert!(s.client.is_token_allowed(&s.token));
}

// ── Depeg ─────────────────────────────────────────────────────────────────────

#[test]
fn deviation_beyond_limit_suspends_token() {
    let s = setup();
    set_price(&s, ONE + ONE / 100 + 1);
    assert!(s.client.check_peg(&s.token));
    assert!(!s.client.is_token_allowed(&s.token));
    assert!(!s.client.is_token_allowed_for_new(&s.token));

    let record = s.client.get_token_suspension(&s.token).unwrap();
    assert_eq!(record.expiry_ledger, DEPEG_SUSPENSION_EXPIRY);
}

#[test]
fn price_drop_below_peg_suspends_token() {
    let s = setup();
    set_price(&s, ONE * 95 / 100); // -5%
    assert!(s.client.check_peg(&s.token));
    assert!(!s.client.is_token_allowed(&s.token));
}

#[test]
fn depeg_emits_event_and_records_history() {
    let s = setup();
    set_price(&s, ONE * 97 / 100); // -3% = 300 bps
    s.client.check_peg(&s.token);

    let expected: Vec<Val> =
        (Symbol::new(&s.env, "token_depegged"), s.token.clone()).into_val(&s.env);
    assert!(has_event(&s.env, expected));

    let history = s.client.get_suspension_history(&s.token);
    assert_eq!(history.len(), 1);
    let entry = history.get(0).unwrap();
    assert_eq!(entry.actor, SuspensionActor::DepegMonitor);
    assert_eq!(entry.suspended_by, s.client.address);
    assert_eq!(entry.expiry_ledger, DEPEG_SUSPENSION_EXPIRY);
}

#[test]
fn anyone_can_trigger_the_check_without_auth() {
    let s = setup();
    set_price(&s, ONE / 2);
    // Drop the mocked auths: check_peg must not require any signature.
    s.env.set_auths(&[]);
    assert!(s.client.check_peg(&s.token));
    assert!(!s.client.is_token_allowed(&s.token));
}

#[test]
fn depeg_suspension_never_lapses_on_its_own() {
    let s = setup();
    set_price(&s, ONE / 2);
    s.client.check_peg(&s.token);
    advance_ledgers(&s.env, 10_000_000);
    assert!(!s.client.is_token_allowed(&s.token));
    // The price recovering does not reinstate the token either.
    set_price(&s, ONE);
    assert!(!s.client.check_peg(&s.token));
    assert!(!s.client.is_token_allowed(&s.token));
}

#[test]
fn repeated_check_while_suspended_is_a_no_op() {
    let s = setup();
    set_price(&s, ONE / 2);
    assert!(s.client.check_peg(&s.token));
    advance_ledgers(&s.env, 10);
    assert!(s.client.check_peg(&s.token));
    assert_eq!(s.client.get_suspension_history(&s.token).len(), 1);
}

#[test]
fn depeg_replaces_a_shorter_timed_suspension() {
    let s = setup();
    s.client.suspend_token_timed(
        &s.admin,
        &s.token,
        &100,
        &BytesN::from_array(&s.env, &[1u8; 32]),
    );
    set_price(&s, ONE / 2);
    assert!(s.client.check_peg(&s.token));
    // Past the timed suspension's expiry the token is still suspended.
    advance_ledgers(&s.env, 1_000);
    assert!(!s.client.is_token_allowed(&s.token));
    assert_eq!(
        s.client
            .get_token_suspension(&s.token)
            .unwrap()
            .expiry_ledger,
        DEPEG_SUSPENSION_EXPIRY
    );
}

// ── Reinstatement ─────────────────────────────────────────────────────────────

#[test]
fn admin_reinstates_a_depegged_token() {
    let s = setup();
    set_price(&s, ONE / 2);
    s.client.check_peg(&s.token);
    s.client.lift_token_suspension(&s.admin, &s.token);
    assert!(s.client.is_token_allowed(&s.token));
    assert!(s.client.get_token_suspension(&s.token).is_none());
}

#[test]
#[should_panic(expected = "Unauthorized: caller is not admin")]
fn only_admin_can_reinstate() {
    let s = setup();
    set_price(&s, ONE / 2);
    s.client.check_peg(&s.token);
    s.client
        .lift_token_suspension(&Address::generate(&s.env), &s.token);
}

#[test]
fn reinstated_token_is_suspended_again_if_still_depegged() {
    let s = setup();
    set_price(&s, ONE / 2);
    s.client.check_peg(&s.token);
    s.client.lift_token_suspension(&s.admin, &s.token);
    assert!(s.client.check_peg(&s.token));
    assert!(!s.client.is_token_allowed(&s.token));
    assert_eq!(s.client.get_suspension_history(&s.token).len(), 2);
}

// ── Oracle failures never suspend ─────────────────────────────────────────────

#[test]
fn stale_price_is_rejected() {
    let s = setup();
    set_price_at(&s, ONE / 2, NOW - MAX_AGE - 1);
    assert_eq!(
        s.client.try_check_peg(&s.token),
        Err(Ok(Error::OraclePriceStale.into()))
    );
    assert!(s.client.is_token_allowed(&s.token));
}

#[test]
fn price_exactly_at_max_age_is_used() {
    let s = setup();
    set_price_at(&s, ONE / 2, NOW - MAX_AGE);
    assert!(s.client.check_peg(&s.token));
}

#[test]
fn missing_price_is_rejected() {
    let s = setup();
    s.oracle.set_price(&None);
    assert_eq!(
        s.client.try_check_peg(&s.token),
        Err(Ok(Error::OraclePriceUnavailable.into()))
    );
    assert!(s.client.is_token_allowed(&s.token));
}

#[test]
fn non_positive_price_is_rejected() {
    let s = setup();
    set_price(&s, 0);
    assert_eq!(
        s.client.try_check_peg(&s.token),
        Err(Ok(Error::OraclePriceUnavailable.into()))
    );
    assert!(s.client.is_token_allowed(&s.token));
}

#[test]
fn failing_oracle_is_rejected() {
    let s = setup();
    s.oracle.set_broken(&true);
    assert_eq!(
        s.client.try_check_peg(&s.token),
        Err(Ok(Error::OraclePriceUnavailable.into()))
    );
    assert!(s.client.is_token_allowed(&s.token));
}

#[test]
fn delisted_token_cannot_be_checked() {
    let s = setup();
    s.client.remove_token(&s.admin, &s.token);
    set_price(&s, ONE / 2);
    assert_eq!(
        s.client.try_check_peg(&s.token),
        Err(Ok(Error::TokenNotWhitelisted.into()))
    );
}

#[test]
fn unpegged_token_cannot_be_checked() {
    let s = setup();
    let other = Address::generate(&s.env);
    s.client.add_token(&s.admin, &other);
    assert_eq!(
        s.client.try_check_peg(&other),
        Err(Ok(Error::TokenNotPegged.into()))
    );
}
