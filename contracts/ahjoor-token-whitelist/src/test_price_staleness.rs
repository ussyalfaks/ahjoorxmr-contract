#![cfg(test)]
//! #1300: `is_token_usable` rejects tokens whose canonical-oracle price is stale.
extern crate std;

use soroban_sdk::{
    contract, contractimpl,
    testutils::{Address as _, Events, Ledger},
    Address, BytesN, Env, String, Symbol, TryFromVal,
};

use crate::{OracleAsset, PriceData, TokenWhitelistContract, TokenWhitelistContractClient};

/// SEP-40 style oracle whose price is set by the test.
#[contract]
pub struct MockOracle;

#[contractimpl]
impl MockOracle {
    pub fn set_price(env: Env, price: i128, timestamp: u64) {
        env.storage()
            .instance()
            .set(&Symbol::new(&env, "price"), &PriceData { price, timestamp });
    }

    pub fn clear_price(env: Env) {
        env.storage().instance().remove(&Symbol::new(&env, "price"));
    }

    pub fn lastprice(env: Env, _asset: OracleAsset) -> Option<PriceData> {
        env.storage().instance().get(&Symbol::new(&env, "price"))
    }
}

/// Oracle whose `lastprice` always fails.
#[contract]
pub struct BrokenOracle;

#[contractimpl]
impl BrokenOracle {
    pub fn lastprice(_env: Env, _asset: OracleAsset) -> Option<PriceData> {
        panic!("oracle down")
    }
}

const NOW: u64 = 1_000_000;
const MAX_AGE: u64 = 3_600;

struct Setup {
    env: Env,
    client: TokenWhitelistContractClient<'static>,
    admin: Address,
    token: Address,
    oracle: MockOracleClient<'static>,
}

fn setup() -> Setup {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set_timestamp(NOW);
    let id = env.register(TokenWhitelistContract, ());
    let client = TokenWhitelistContractClient::new(&env, &id);
    let admin = Address::generate(&env);
    client.initialize(&admin);
    let token = Address::generate(&env);
    client.add_token(&admin, &token);
    let oracle_id = env.register(MockOracle, ());
    let oracle = MockOracleClient::new(&env, &oracle_id);
    set_oracle(&env, &client, &admin, &token, Some(oracle_id));
    Setup { env, client, admin, token, oracle }
}

fn set_oracle(
    env: &Env,
    client: &TokenWhitelistContractClient,
    admin: &Address,
    token: &Address,
    oracle: Option<Address>,
) {
    client.set_token_metadata(
        admin,
        token,
        &7,
        &String::from_str(env, "TKN"),
        &BytesN::from_array(env, &[0u8; 32]),
        &oracle,
    );
}

/// Number of events named `name` (first topic) in the last invocation.
fn count_events(env: &Env, name: &str) -> u32 {
    let wanted = Symbol::new(env, name);
    env.events()
        .all()
        .iter()
        .filter(|(_, topics, _)| {
            topics
                .get(0)
                .and_then(|t| Symbol::try_from_val(env, &t).ok())
                .map(|s| s == wanted)
                .unwrap_or(false)
        })
        .count() as u32
}

// ── Configuration ───────────────────────────────────────────────────────────

#[test]
fn test_no_max_age_means_no_price_check() {
    let s = setup();
    // No price at all, but no max age either: staleness is not checked.
    assert!(s.client.is_token_usable(&s.token));
    assert!(!s.client.is_price_stale(&s.token));
    assert_eq!(s.client.get_max_price_age(&s.token), None);
}

#[test]
fn test_set_and_remove_max_price_age() {
    let s = setup();
    s.client.set_max_price_age(&s.admin, &s.token, &MAX_AGE);
    assert_eq!(count_events(&s.env, "max_price_age_set"), 1);
    assert_eq!(s.client.get_max_price_age(&s.token), Some(MAX_AGE));

    s.client.remove_max_price_age(&s.admin, &s.token);
    assert_eq!(count_events(&s.env, "max_price_age_removed"), 1);
    assert_eq!(s.client.get_max_price_age(&s.token), None);
    // No price, but no longer checked.
    assert!(s.client.is_token_usable(&s.token));
}

#[test]
#[should_panic(expected = "Error(Contract, #25)")]
fn test_set_max_price_age_zero_rejected() {
    let s = setup();
    s.client.set_max_price_age(&s.admin, &s.token, &0);
}

#[test]
#[should_panic(expected = "Unauthorized: caller is not admin")]
fn test_set_max_price_age_non_admin_rejected() {
    let s = setup();
    let stranger = Address::generate(&s.env);
    s.client.set_max_price_age(&stranger, &s.token, &MAX_AGE);
}

#[test]
#[should_panic(expected = "Token not whitelisted")]
fn test_set_max_price_age_unlisted_token_rejected() {
    let s = setup();
    s.client.set_max_price_age(&s.admin, &Address::generate(&s.env), &MAX_AGE);
}

#[test]
#[should_panic(expected = "Max price age not set")]
fn test_remove_max_price_age_when_unset_panics() {
    let s = setup();
    s.client.remove_max_price_age(&s.admin, &s.token);
}

// ── Staleness ───────────────────────────────────────────────────────────────

#[test]
fn test_fresh_price_is_usable() {
    let s = setup();
    s.client.set_max_price_age(&s.admin, &s.token, &MAX_AGE);
    s.oracle.set_price(&10_000_000, &(NOW - 60));

    assert!(s.client.is_token_usable(&s.token));
    assert_eq!(count_events(&s.env, "token_price_stale"), 0);
    assert!(!s.client.is_price_stale(&s.token));
}

#[test]
fn test_stale_price_makes_token_unusable() {
    let s = setup();
    s.client.set_max_price_age(&s.admin, &s.token, &MAX_AGE);
    s.oracle.set_price(&10_000_000, &(NOW - MAX_AGE - 1));

    assert!(!s.client.is_token_usable(&s.token));
    assert!(s.client.is_price_stale(&s.token));
    // Staleness does not touch existing-position checks.
    assert!(s.client.is_token_allowed(&s.token));
    assert!(s.client.is_whitelisted(&s.token));
}

#[test]
fn test_price_exactly_max_age_old_is_fresh() {
    let s = setup();
    s.client.set_max_price_age(&s.admin, &s.token, &MAX_AGE);
    s.oracle.set_price(&10_000_000, &(NOW - MAX_AGE));
    assert!(s.client.is_token_usable(&s.token));

    s.env.ledger().set_timestamp(NOW + 1);
    assert!(!s.client.is_token_usable(&s.token));
}

#[test]
fn test_price_ages_out_as_ledger_time_advances() {
    let s = setup();
    s.client.set_max_price_age(&s.admin, &s.token, &MAX_AGE);
    s.oracle.set_price(&10_000_000, &NOW);
    assert!(s.client.is_token_usable(&s.token));

    s.env.ledger().set_timestamp(NOW + MAX_AGE + 1);
    assert!(!s.client.is_token_usable(&s.token));
}

#[test]
fn test_stale_event_emitted_only_on_first_detection() {
    let s = setup();
    s.client.set_max_price_age(&s.admin, &s.token, &MAX_AGE);
    s.oracle.set_price(&10_000_000, &(NOW - MAX_AGE - 1));

    assert!(!s.client.is_token_usable(&s.token));
    assert_eq!(count_events(&s.env, "token_price_stale"), 1);

    // Still stale: no repeat event.
    assert!(!s.client.is_token_usable(&s.token));
    assert_eq!(count_events(&s.env, "token_price_stale"), 0);

    // Read-only view never emits.
    assert!(s.client.is_price_stale(&s.token));
    assert_eq!(count_events(&s.env, "token_price_stale"), 0);
}

#[test]
fn test_recovery_emits_fresh_and_rearms_stale_event() {
    let s = setup();
    s.client.set_max_price_age(&s.admin, &s.token, &MAX_AGE);
    s.oracle.set_price(&10_000_000, &(NOW - MAX_AGE - 1));
    assert!(!s.client.is_token_usable(&s.token));
    assert_eq!(count_events(&s.env, "token_price_stale"), 1);

    // Oracle publishes a new price: usable again, recovery is signalled once.
    s.oracle.set_price(&10_000_000, &NOW);
    assert!(s.client.is_token_usable(&s.token));
    assert_eq!(count_events(&s.env, "token_price_fresh"), 1);
    assert!(s.client.is_token_usable(&s.token));
    assert_eq!(count_events(&s.env, "token_price_fresh"), 0);

    // A new staleness episode is reported again.
    s.env.ledger().set_timestamp(NOW + MAX_AGE + 1);
    assert!(!s.client.is_token_usable(&s.token));
    assert_eq!(count_events(&s.env, "token_price_stale"), 1);
}

// ── Fail-closed cases ───────────────────────────────────────────────────────

#[test]
fn test_missing_price_is_stale() {
    let s = setup();
    s.client.set_max_price_age(&s.admin, &s.token, &MAX_AGE);
    s.oracle.clear_price();
    assert!(!s.client.is_token_usable(&s.token));
    assert_eq!(count_events(&s.env, "token_price_stale"), 1);
}

#[test]
fn test_non_positive_price_is_stale() {
    let s = setup();
    s.client.set_max_price_age(&s.admin, &s.token, &MAX_AGE);
    s.oracle.set_price(&0, &NOW);
    assert!(!s.client.is_token_usable(&s.token));
}

#[test]
fn test_token_without_canonical_oracle_is_stale() {
    let s = setup();
    set_oracle(&s.env, &s.client, &s.admin, &s.token, None);
    s.client.set_max_price_age(&s.admin, &s.token, &MAX_AGE);
    assert!(!s.client.is_token_usable(&s.token));
    assert!(s.client.is_price_stale(&s.token));
}

#[test]
fn test_failing_oracle_is_stale_without_reverting() {
    let s = setup();
    let broken = s.env.register(BrokenOracle, ());
    set_oracle(&s.env, &s.client, &s.admin, &s.token, Some(broken));
    s.client.set_max_price_age(&s.admin, &s.token, &MAX_AGE);
    assert!(!s.client.is_token_usable(&s.token));
}

#[test]
fn test_remove_token_clears_max_price_age() {
    let s = setup();
    s.client.set_max_price_age(&s.admin, &s.token, &MAX_AGE);
    s.client.remove_token(&s.admin, &s.token);
    assert_eq!(s.client.get_max_price_age(&s.token), None);

    s.client.add_token(&s.admin, &s.token);
    assert!(s.client.is_token_usable(&s.token));
}

// ── Pre-existing quota path ─────────────────────────────────────────────────

#[test]
fn test_is_token_usable_with_short_quota_period_does_not_divide_by_zero() {
    let s = setup();
    // period_ledgers < VOLUME_AGG_BUCKET_COUNT used to make bucket_span 0.
    s.client.set_token_quota(&s.admin, &s.token, &100, &10, &None);
    assert!(s.client.is_token_usable(&s.token));
    s.client.record_token_volume(&s.token, &100);
    assert!(!s.client.is_token_usable(&s.token));
}
