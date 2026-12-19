//! Rotating admin role (#1293).
//!
//! A group can opt in while it is still forming (round 0, no contributions
//! yet). From then on, every time a new cycle starts the admin role moves to
//! the next eligible address in the rotation order. Members who have exited,
//! been removed, suspended or banned are skipped. If nobody is eligible the
//! current admin stays in place.

use crate::errors::ExtError5;
use crate::{bans, events, DataKey, DataKey2};
use soroban_sdk::{contractevent, contracttype, panic_with_error, Address, Env, Vec};

#[contracttype]
#[derive(Clone)]
pub enum AdminRotationKey {
    /// Vec<Address> — rotation order; present = rotation enabled.
    Order,
    /// u32 — index in `Order` of the member who holds the admin role.
    Index,
}

#[contractevent(topics = ["admin_rotation_enabled"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdminRotationEnabled {
    pub order: Vec<Address>,
}

#[contractevent(topics = ["admin_rotated"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdminRotated {
    #[topic]
    pub cycle: u32,
    pub old_admin: Address,
    pub new_admin: Address,
}

pub(crate) fn get_order(env: &Env) -> Option<Vec<Address>> {
    env.storage().instance().get(&AdminRotationKey::Order)
}

/// Enables rotation. `order` defaults to the member list. Only allowed before
/// the group has started (round 0 with no contributions).
pub(crate) fn enable(env: &Env, order: Option<Vec<Address>>) {
    if get_order(env).is_some() {
        panic_with_error!(env, ExtError5::AdminRotationAlreadyEnabled);
    }
    let round: u32 = env
        .storage()
        .instance()
        .get(&DataKey::CurrentRound)
        .unwrap_or(0);
    let paid: Vec<Address> = env
        .storage()
        .instance()
        .get(&DataKey::PaidMembers)
        .unwrap_or(Vec::new(env));
    if round != 0 || !paid.is_empty() {
        panic_with_error!(env, ExtError5::AdminRotationGroupStarted);
    }

    let members: Vec<Address> = env
        .storage()
        .instance()
        .get(&DataKey::Members)
        .expect("Not initialized");
    let order = order.unwrap_or(members.clone());
    if order.is_empty() {
        panic_with_error!(env, ExtError5::InvalidAdminRotationOrder);
    }
    for i in 0..order.len() {
        let addr = order.get_unchecked(i);
        if !members.contains(&addr) {
            panic_with_error!(env, ExtError5::InvalidAdminRotationOrder);
        }
        for j in (i + 1)..order.len() {
            if order.get_unchecked(j) == addr {
                panic_with_error!(env, ExtError5::InvalidAdminRotationOrder);
            }
        }
    }

    // If the current admin is in the order, rotation continues after them;
    // otherwise the first cycle hands the role to order[0].
    let admin: Address = env
        .storage()
        .instance()
        .get(&DataKey::Admin)
        .expect("Not initialized");
    let index = order.first_index_of(&admin).unwrap_or(order.len() - 1);

    env.storage()
        .instance()
        .set(&AdminRotationKey::Order, &order);
    env.storage()
        .instance()
        .set(&AdminRotationKey::Index, &index);
    AdminRotationEnabled { order }.publish(env);
}

fn is_eligible(env: &Env, addr: &Address) -> bool {
    let members: Vec<Address> = env
        .storage()
        .instance()
        .get(&DataKey::Members)
        .unwrap_or(Vec::new(env));
    let exited: Vec<Address> = env
        .storage()
        .instance()
        .get(&DataKey::ExitedMembers)
        .unwrap_or(Vec::new(env));
    let suspended: Vec<Address> = env
        .storage()
        .instance()
        .get(&DataKey::SuspendedMembers)
        .unwrap_or(Vec::new(env));
    members.contains(addr)
        && !exited.contains(addr)
        && !suspended.contains(addr)
        && !bans::is_banned(env, addr)
}

/// Hands the admin role to the next eligible member. Called at cycle start.
pub(crate) fn on_cycle_start(env: &Env, cycle: u32) {
    let Some(order) = get_order(env) else {
        return;
    };
    let len = order.len();
    let current: u32 = env
        .storage()
        .instance()
        .get(&AdminRotationKey::Index)
        .unwrap_or(0);

    for step in 1..=len {
        let idx = (current + step) % len;
        let candidate = order.get_unchecked(idx);
        if !is_eligible(env, &candidate) {
            continue;
        }
        env.storage().instance().set(&AdminRotationKey::Index, &idx);
        let old_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Not initialized");
        if old_admin == candidate {
            return;
        }
        env.storage().instance().set(&DataKey::Admin, &candidate);
        // A pending two-step transfer is superseded by the rotation.
        env.storage().instance().remove(&DataKey2::ProposedAdmin);
        events::emit_admin_transferred(env, old_admin.clone(), candidate.clone());
        AdminRotated {
            cycle,
            old_admin,
            new_admin: candidate,
        }
        .publish(env);
        return;
    }
}
