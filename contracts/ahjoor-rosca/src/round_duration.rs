//! Governance-driven round duration changes. A passed `ChangeRoundDuration`
//! proposal is stored as the pending round duration and applied by
//! `reset_round_state` when the next round starts; the current round is never
//! altered.

use crate::errors::ExtError;
use crate::{events, DataKey, DataKey4};
use soroban_sdk::{panic_with_error, Env};

/// Validates `execution_data` for a `ChangeRoundDuration` proposal against the
/// bounds set via `set_round_duration_bounds`. Returns the duration in seconds.
pub(crate) fn validate(env: &Env, execution_data: Option<i128>) -> u64 {
    let duration = match execution_data.and_then(|d| u64::try_from(d).ok()) {
        Some(d) => d,
        None => panic_with_error!(env, ExtError::RoundDurationOutOfBounds),
    };

    let min_dur: u64 = env
        .storage()
        .instance()
        .get(&DataKey4::MinRoundDuration)
        .unwrap_or(60);
    let max_dur: u64 = env
        .storage()
        .instance()
        .get(&DataKey4::MaxRoundDuration)
        .unwrap_or(u64::MAX);
    if duration < min_dur || duration > max_dur {
        panic_with_error!(env, ExtError::RoundDurationOutOfBounds);
    }
    duration
}

/// Schedules `duration` to apply from the next round. Re-validates against the
/// current bounds, since they may have changed since the proposal was created.
pub(crate) fn schedule(env: &Env, execution_data: Option<i128>) {
    let duration = validate(env, execution_data);

    let old_duration: u64 = env
        .storage()
        .instance()
        .get(&DataKey::RoundDuration)
        .unwrap_or(0);
    let current_round: u32 = env
        .storage()
        .instance()
        .get(&DataKey::CurrentRound)
        .unwrap_or(0);

    env.storage()
        .instance()
        .set(&DataKey4::PendingRoundDuration, &duration);
    events::emit_round_duration_update_scheduled(
        env,
        old_duration,
        duration,
        current_round + 1,
    );
}
