//! Optional reporting of dispute outcomes to the cross-contract reputation
//! registry (`ahjoor-common::reputation`). When a registry is configured, the
//! losing party of a dispute receives a negative signal and the winning party
//! receives a positive one, so other Ahjoor contracts can see the user's
//! counterparty history.
//!
//! Reporting is best-effort: if the registry rejects the call (for example
//! this escrow contract is not allowlisted), the dispute resolution still
//! succeeds.

use crate::DataKey3;
use soroban_sdk::{contractclient, Address, Env};

/// Normalized score (0..=10_000, higher is better) recorded for a party that
/// won a dispute outright.
const WINNER_SCORE: u32 = 7_500;
/// Normalized score (0..=10_000, higher is better) recorded for a party that
/// lost a dispute outright.
const LOSER_SCORE: u32 = 2_500;
/// Raw signal in the escrow's own units: +1 for a win, -1 for a loss.
const WINNER_RAW_SCORE: i128 = 1;
const LOSER_RAW_SCORE: i128 = -1;

/// Minimal interface of the reputation registry.
#[contractclient(name = "ReputationRegistryClient")]
pub trait ReputationRegistryInterface {
    fn report_signal(env: Env, source: Address, user: Address, raw_score: i128, score: u32);
}

pub(crate) fn registry(env: &Env) -> Option<Address> {
    env.storage().instance().get(&DataKey3::ReputationRegistry)
}

pub(crate) fn set_registry(env: &Env, registry: &Option<Address>) {
    match registry {
        Some(addr) => env
            .storage()
            .instance()
            .set(&DataKey3::ReputationRegistry, addr),
        None => env
            .storage()
            .instance()
            .remove(&DataKey3::ReputationRegistry),
    }
}

/// Reports a dispute outcome to the configured registry, if any: a positive
/// signal for `winner` and a negative signal for `loser`.
pub(crate) fn report_outcome(env: &Env, winner: &Address, loser: &Address) {
    if let Some(addr) = registry(env) {
        let client = ReputationRegistryClient::new(env, &addr);
        let source = env.current_contract_address();
        let _ = client.try_report_signal(&source, winner, &WINNER_RAW_SCORE, &WINNER_SCORE);
        let _ = client.try_report_signal(&source, loser, &LOSER_RAW_SCORE, &LOSER_SCORE);
    }
}
