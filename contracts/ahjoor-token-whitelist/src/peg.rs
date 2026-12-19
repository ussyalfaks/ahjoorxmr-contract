//! Stablecoin depeg auto-suspension (#1301).
//!
//! The admin marks a whitelisted token as pegged with a target price, a max
//! deviation in basis points and the oracle to read. Anyone can then call
//! `check_peg`: when the oracle price deviates from the target by more than
//! the limit, the token is suspended with no expiry, so consuming contracts
//! stop accepting it at once. Only the admin can reinstate it, with
//! `lift_token_suspension`.
//!
//! The oracle must expose a Reflector-style
//! `lastprice(base, quote) -> Option<PriceData>`; `target_price` uses the
//! oracle's price scale (Reflector: 10^7, so a 1:1 peg is `10_000_000`).

use soroban_sdk::{contractclient, contractevent, contracttype, Address, Env};

/// Ledger used as the expiry of a depeg suspension: it never lapses on its
/// own, so the token stays suspended until the admin lifts it.
pub const DEPEG_SUSPENSION_EXPIRY: u32 = u32::MAX;

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PegConfig {
    /// Oracle queried with `lastprice(token, quote)`.
    pub oracle: Address,
    /// Asset the peg is quoted against (e.g. the USD reference asset).
    pub quote: Address,
    /// Expected price, in the oracle's price scale. Always positive.
    pub target_price: i128,
    /// Largest allowed deviation from `target_price`, in bps (1..=10_000).
    pub max_deviation_bps: u32,
    /// Oldest oracle price `check_peg` will act on, in seconds. Non-zero.
    pub max_price_age_secs: u64,
}

/// Price returned by the oracle. Field names match the Reflector
/// `PriceData` so the value decodes from it.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PegPriceData {
    pub price: i128,
    pub timestamp: u64,
}

#[contractclient(name = "PegOracleClient")]
pub trait PegOracleInterface {
    fn lastprice(env: Env, base: Address, quote: Address) -> Option<PegPriceData>;
}

#[contracttype]
#[derive(Clone)]
pub enum PegKey {
    /// PegConfig of a pegged token (persistent).
    TokenPeg(Address),
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TokenPegSet {
    #[topic]
    pub token: Address,
    pub oracle: Address,
    pub quote: Address,
    pub target_price: i128,
    pub max_deviation_bps: u32,
    pub max_price_age_secs: u64,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TokenPegRemoved {
    #[topic]
    pub token: Address,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TokenDepegged {
    #[topic]
    pub token: Address,
    pub price: i128,
    pub target_price: i128,
    /// Observed deviation, in bps (rounded down).
    pub deviation_bps: i128,
    pub max_deviation_bps: u32,
}

/// Deviation of `price` from `target` in bps, rounded down. `target` > 0.
pub fn deviation_bps(price: i128, target: i128) -> i128 {
    let diff = if price > target {
        price - target
    } else {
        target - price
    };
    diff.saturating_mul(10_000) / target
}

/// True when `price` is further than `max_bps` from `target`. Exact: it
/// compares `|price - target| * 10_000` with `max_bps * target`, so a
/// deviation of 50.4 bps is beyond a 50 bps limit.
pub fn is_depegged(price: i128, target: i128, max_bps: u32) -> bool {
    let diff = if price > target {
        price - target
    } else {
        target - price
    };
    diff.saturating_mul(10_000) > (max_bps as i128).saturating_mul(target)
}
