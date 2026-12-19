//! Admin commission: a capped share of each round payout paid to the group
//! admin. The rate is fixed at creation and can only be changed afterwards by
//! a passed `ChangeAdminCommission` governance proposal.

use crate::errors::ExtError4;
use crate::{events, DataKey, DataKey6};
use soroban_sdk::{panic_with_error, Address, Env};

/// Protocol ceiling on the admin commission (5%).
pub const MAX_ADMIN_COMMISSION_BPS: u32 = 500;

/// Validates a commission rate and returns it as `u32`.
pub(crate) fn validate(env: &Env, bps: i128) -> u32 {
    if bps < 0 {
        panic_with_error!(env, ExtError4::InvalidAdminCommission);
    }
    if bps > MAX_ADMIN_COMMISSION_BPS as i128 {
        panic_with_error!(env, ExtError4::AdminCommissionExceedsMaximum);
    }
    bps as u32
}

pub(crate) fn get_bps(env: &Env) -> u32 {
    env.storage()
        .instance()
        .get(&DataKey6::AdminCommissionBps)
        .unwrap_or(0)
}

/// Commission owed on a gross payout amount. Zero when no commission is set.
pub(crate) fn commission_on(env: &Env, gross: i128) -> i128 {
    let bps = get_bps(env);
    if bps == 0 || gross <= 0 {
        return 0;
    }
    gross * (bps as i128) / 10_000
}

pub(crate) fn admin(env: &Env) -> Address {
    env.storage()
        .instance()
        .get(&DataKey::Admin)
        .expect("Admin not set")
}

/// Applies a passed `ChangeAdminCommission` proposal. `execution_data` carries
/// the new rate in basis points.
pub(crate) fn apply_proposal(env: &Env, execution_data: Option<i128>) {
    let new_bps = match execution_data {
        Some(d) => validate(env, d),
        None => panic_with_error!(env, ExtError4::InvalidAdminCommission),
    };
    let old_bps = get_bps(env);
    env.storage()
        .instance()
        .set(&DataKey6::AdminCommissionBps, &new_bps);
    events::emit_admin_commission_updated(env, old_bps, new_bps);
}
