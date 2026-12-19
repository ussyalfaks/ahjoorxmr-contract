//! #1291: Insurance contributions priced by member credit score.
//!
//! The admin sets a base insurance rate (`InsuranceContributionBps`) and an
//! optional list of credit score bands. A member's effective rate is the base
//! rate scaled by the multiplier of the highest band whose `min_score` is at
//! or below the member's score. Members below every band (or groups with no
//! bands) pay the base rate.

use crate::errors::ExtError4;
use crate::types::{DataKey2, DataKey6, InsuranceScoreBand, MemberScore, PersistentKey};
use soroban_sdk::{panic_with_error, Address, Env, Map, Vec};

/// 1x multiplier.
pub(crate) const UNIT_BPS: u32 = 10_000;
/// Upper bound on configured bands so the lookup stays cheap.
pub(crate) const MAX_BANDS: u32 = 10;
/// Highest multiplier a band may apply (10x).
pub(crate) const MAX_MULTIPLIER_BPS: u32 = 100_000;

pub(crate) fn base_rate_bps(env: &Env) -> u32 {
    env.storage()
        .instance()
        .get(&DataKey2::InsuranceContributionBps)
        .unwrap_or(0)
}

pub(crate) fn set_base_rate_bps(env: &Env, bps: u32) {
    if bps > UNIT_BPS {
        panic_with_error!(env, ExtError4::InvalidInsuranceRate);
    }
    env.storage()
        .instance()
        .set(&DataKey2::InsuranceContributionBps, &bps);
}

pub(crate) fn bands(env: &Env) -> Vec<InsuranceScoreBand> {
    env.storage()
        .instance()
        .get(&DataKey6::InsuranceScoreBands)
        .unwrap_or(Vec::new(env))
}

/// Validates and stores `bands`. An empty list clears the configuration.
pub(crate) fn set_bands(env: &Env, bands: &Vec<InsuranceScoreBand>) {
    if bands.len() > MAX_BANDS {
        panic_with_error!(env, ExtError4::InvalidInsuranceBands);
    }
    let mut prev: Option<i128> = None;
    for band in bands.iter() {
        if band.multiplier_bps == 0 || band.multiplier_bps > MAX_MULTIPLIER_BPS {
            panic_with_error!(env, ExtError4::InvalidInsuranceBands);
        }
        if let Some(p) = prev {
            if band.min_score <= p {
                panic_with_error!(env, ExtError4::InvalidInsuranceBands);
            }
        }
        prev = Some(band.min_score);
    }
    if bands.is_empty() {
        env.storage().instance().remove(&DataKey6::InsuranceScoreBands);
    } else {
        env.storage()
            .instance()
            .set(&DataKey6::InsuranceScoreBands, bands);
    }
}

fn member_score(env: &Env, member: &Address) -> i128 {
    let scores: Map<Address, MemberScore> = env
        .storage()
        .persistent()
        .get(&PersistentKey::MemberCreditScores)
        .unwrap_or(Map::new(env));
    scores.get(member.clone()).map(|s| s.score).unwrap_or(0)
}

/// Multiplier (bps) of the band `member` falls into; `UNIT_BPS` if none.
pub(crate) fn member_multiplier_bps(env: &Env, member: &Address) -> u32 {
    let bands = bands(env);
    if bands.is_empty() {
        return UNIT_BPS;
    }
    let score = member_score(env, member);
    let mut multiplier = UNIT_BPS;
    for band in bands.iter() {
        if score >= band.min_score {
            multiplier = band.multiplier_bps;
        } else {
            break;
        }
    }
    multiplier
}

/// Effective insurance contribution rate (bps of the contribution) for `member`.
pub(crate) fn member_rate_bps(env: &Env, member: &Address) -> u32 {
    let base = base_rate_bps(env);
    if base == 0 {
        return 0;
    }
    ((base as u64 * member_multiplier_bps(env, member) as u64) / UNIT_BPS as u64) as u32
}
