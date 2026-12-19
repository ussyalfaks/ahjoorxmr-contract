//! Optional reporting of members' credit scores to the cross-contract
//! reputation registry (`ahjoor-common::reputation`). When a registry is
//! configured, every credit score change is reported so other Ahjoor
//! contracts can see the member's ROSCA history.
//!
//! Reporting is best-effort: if the registry rejects the call (for example
//! this group is not allowlisted), the ROSCA operation still succeeds.
//!
//! #1292: the admin can also gate joining on the registry's *combined*
//! score, which folds in the member's record in escrow, refunds and other
//! sources. When a minimum is set and a registry is configured, every join
//! path reads the joiner's combined score and rejects it below the minimum.
//! A user no source has reported for counts as `NEUTRAL_SCORE`. If the
//! registry cannot be read, the configured `RegistryFailureMode` decides
//! (default `Deny`).

use crate::errors::ExtError5;
use crate::DataKey6;
use ahjoor_common::reputation::Reputation;
use soroban_sdk::{contractclient, contractevent, contracttype, panic_with_error, Address, Env};

/// Normalized score (0..=10_000, higher is better) of a member with a credit
/// score of 0.
const NEUTRAL_SCORE: i128 = 5_000;
/// Normalized points per credit score point (an on-time contribution is
/// +10 credit points by default, i.e. +100 normalized).
const SCORE_PER_CREDIT_POINT: i128 = 10;
const MAX_SCORE: i128 = 10_000;

/// Minimal interface of the reputation registry.
#[contractclient(name = "ReputationRegistryClient")]
pub trait ReputationRegistryInterface {
    fn report_signal(env: Env, source: Address, user: Address, raw_score: i128, score: u32);

    fn get_reputation(env: Env, user: Address) -> Reputation;
}

/// What joining does when the reputation registry cannot be read.
#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RegistryFailureMode {
    /// Let the join through as if no minimum were set.
    Allow = 0,
    /// Reject the join with `ReputationRegistryUnavailable` (default).
    Deny = 1,
}

#[contracttype]
#[derive(Clone)]
pub enum ReputationGateKey {
    /// u32 — minimum combined registry score to join; 0 = off (instance).
    MinCombinedScore,
    /// RegistryFailureMode — absent means `Deny` (instance).
    RegistryFailMode,
}

#[contractevent(topics = ["min_combined_score_set"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MinCombinedScoreSet {
    pub min_score: u32,
}

#[contractevent(topics = ["registry_failure_mode_set"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RegistryFailureModeSet {
    pub mode: RegistryFailureMode,
}

pub(crate) fn registry(env: &Env) -> Option<Address> {
    env.storage().instance().get(&DataKey6::ReputationRegistry)
}

pub(crate) fn set_registry(env: &Env, registry: &Option<Address>) {
    match registry {
        Some(addr) => env
            .storage()
            .instance()
            .set(&DataKey6::ReputationRegistry, addr),
        None => env
            .storage()
            .instance()
            .remove(&DataKey6::ReputationRegistry),
    }
}

/// Maps a ROSCA credit score onto the registry's 0..=10_000 scale.
pub(crate) fn normalize(credit_score: i128) -> u32 {
    NEUTRAL_SCORE
        .saturating_add(credit_score.saturating_mul(SCORE_PER_CREDIT_POINT))
        .clamp(0, MAX_SCORE) as u32
}

/// Reports `member`'s credit score to the configured registry, if any.
pub(crate) fn report(env: &Env, member: &Address, credit_score: i128) {
    if let Some(addr) = registry(env) {
        let client = ReputationRegistryClient::new(env, &addr);
        let _ = client.try_report_signal(
            &env.current_contract_address(),
            member,
            &credit_score,
            &normalize(credit_score),
        );
    }
}

pub(crate) fn set_min_combined_score(env: &Env, min_score: u32) {
    if min_score as i128 > MAX_SCORE {
        panic_with_error!(env, ExtError5::InvalidMinCombinedScore);
    }
    env.storage()
        .instance()
        .set(&ReputationGateKey::MinCombinedScore, &min_score);
    MinCombinedScoreSet { min_score }.publish(env);
}

pub(crate) fn min_combined_score(env: &Env) -> u32 {
    env.storage()
        .instance()
        .get(&ReputationGateKey::MinCombinedScore)
        .unwrap_or(0)
}

pub(crate) fn set_failure_mode(env: &Env, mode: RegistryFailureMode) {
    env.storage()
        .instance()
        .set(&ReputationGateKey::RegistryFailMode, &mode);
    RegistryFailureModeSet { mode }.publish(env);
}

pub(crate) fn failure_mode(env: &Env) -> RegistryFailureMode {
    env.storage()
        .instance()
        .get(&ReputationGateKey::RegistryFailMode)
        .unwrap_or(RegistryFailureMode::Deny)
}

/// Panics unless `member` may join under the combined-score gate. A no-op
/// while no minimum is set or no registry is configured.
pub(crate) fn require_min_combined_score(env: &Env, member: &Address) {
    let min = min_combined_score(env);
    if min == 0 {
        return;
    }
    let Some(addr) = registry(env) else {
        return;
    };
    match ReputationRegistryClient::new(env, &addr).try_get_reputation(member) {
        Ok(Ok(reputation)) => {
            let score = reputation.combined_score.unwrap_or(NEUTRAL_SCORE as u32);
            if score < min {
                panic_with_error!(env, ExtError5::CombinedScoreTooLow);
            }
        }
        _ => {
            if failure_mode(env) == RegistryFailureMode::Deny {
                panic_with_error!(env, ExtError5::ReputationRegistryUnavailable);
            }
        }
    }
}
