//! Optional reporting of dispute outcomes to the cross-contract reputation
//! registry (`ahjoor-common::reputation`). When a dispute resolves, the losing
//! party gets a signal: a customer who loses reports their dispute history,
//! and a merchant who loses reports a chargeback.
//!
//! The registry keeps only the latest signal per (user, source), so the
//! number of lost disputes is tracked here and reported cumulatively.
//!
//! Reporting is best-effort: if the registry rejects the call (for example
//! this contract is not allowlisted), dispute resolution still succeeds.

use crate::{DataKey4, PERSISTENT_BUMP_AMOUNT, PERSISTENT_LIFETIME_THRESHOLD};
use ahjoor_common::reputation::{ReputationRegistryClient, MAX_SCORE};
use soroban_sdk::{Address, Env};

/// Normalized points (0..=MAX_SCORE, higher is better) lost per lost dispute.
const SCORE_PER_LOST_DISPUTE: u32 = 1_000;

pub(crate) fn registry(env: &Env) -> Option<Address> {
    env.storage().instance().get(&DataKey4::ReputationRegistry)
}

pub(crate) fn set_registry(env: &Env, registry: &Option<Address>) {
    match registry {
        Some(addr) => env
            .storage()
            .instance()
            .set(&DataKey4::ReputationRegistry, addr),
        None => env
            .storage()
            .instance()
            .remove(&DataKey4::ReputationRegistry),
    }
}

/// Maps a lost-dispute count (higher is worse) onto the registry's
/// 0..=MAX_SCORE scale (higher is better).
pub(crate) fn normalize(lost: u32) -> u32 {
    MAX_SCORE - lost.saturating_mul(SCORE_PER_LOST_DISPUTE).min(MAX_SCORE)
}

/// Records one more lost dispute for `loser` and reports the cumulative
/// count to the configured registry, if any. The count is kept even when no
/// registry is configured so the history is complete if one is added later.
pub(crate) fn report_lost_dispute(env: &Env, loser: &Address) {
    let key = DataKey4::DisputesLost(loser.clone());
    let lost = env
        .storage()
        .persistent()
        .get::<_, u32>(&key)
        .unwrap_or(0)
        .saturating_add(1);
    env.storage().persistent().set(&key, &lost);
    env.storage()
        .persistent()
        .extend_ttl(&key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);

    if let Some(addr) = registry(env) {
        let client = ReputationRegistryClient::new(env, &addr);
        let _ = client.try_report_signal(
            &env.current_contract_address(),
            loser,
            &(lost as i128),
            &normalize(lost),
        );
    }
}
