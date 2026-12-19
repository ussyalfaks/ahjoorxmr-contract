//! # Ahjoor Address Book
//!
//! A protocol-level registry that maps well-known **names** to **contract /
//! account addresses**.  Instead of every contract hard-coding or separately
//! storing addresses for the token whitelist, pause registry, reputation
//! registry, refund contract, etc., each contract can call `resolve(name)` on
//! the address book to discover its dependencies at runtime.  When a contract
//! is redeployed only the address book needs to be updated — all other
//! contracts pick up the new address automatically on the next resolve call.
//!
//! ## Design
//!
//! * **Admin-managed** — only the admin may add, update or remove entries.
//!   The admin role uses a two-step propose → accept transfer so the key is
//!   never accidentally abandoned.
//! * **Events on change** — `AddressSet` and `AddressRemoved` are emitted on
//!   every mutation.
//! * **Optional resolution** — `get_address` returns `Option<Address>`;
//!   `resolve` panics with `NameNotFound` for callers that need a hard
//!   failure when a dependency is missing.
//! * **Lightweight client** — other crates can depend on this crate with
//!   `default-features = false` to get only the `AddressBookClient` without
//!   pulling in the contract implementation.

#![no_std]

use soroban_sdk::{
    contract, contracterror, contractimpl, contracttype, panic_with_error, Address, Env, String,
};

mod events;
mod client;

#[cfg(test)]
mod test;

pub use client::AddressBookClient;

// ── TTL constants ─────────────────────────────────────────────────────────────

const INSTANCE_LIFETIME_THRESHOLD: u32 = 100_000;
const INSTANCE_BUMP_AMOUNT: u32 = 120_000;

const PERSISTENT_LIFETIME_THRESHOLD: u32 = 100_000;
const PERSISTENT_BUMP_AMOUNT: u32 = 120_000;

// ── Maximum name length (bytes) ───────────────────────────────────────────────

/// Names longer than this are rejected to bound storage key size.
const MAX_NAME_LEN: u32 = 64;

// ── Errors ────────────────────────────────────────────────────────────────────

#[contracterror]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AddressBookError {
    /// `initialize` was called more than once.
    AlreadyInitialized = 1,
    /// A write or admin-only operation was attempted by a non-admin caller.
    Unauthorized = 2,
    /// `resolve` was called for a name that has no entry.
    NameNotFound = 3,
    /// The supplied name is empty or exceeds `MAX_NAME_LEN` bytes.
    InvalidName = 4,
    /// `accept_admin` was called but no transfer has been proposed, or the
    /// caller is not the proposed admin.
    NoPendingAdminTransfer = 5,
    /// `initialize` has not been called yet.
    NotInitialized = 6,
}

// ── Storage keys ──────────────────────────────────────────────────────────────

#[contracttype]
#[derive(Clone)]
pub enum DataKey {
    /// `Address` — the current admin.
    Admin,
    /// `Address` — pending admin proposed via `propose_admin`.
    ProposedAdmin,
    /// `Address` — the address stored under a given name.
    Entry(String),
}

// ── Contract ──────────────────────────────────────────────────────────────────

#[cfg(feature = "contract")]
#[contract]
pub struct AddressBookContract;

#[cfg(feature = "contract")]
#[contractimpl]
impl AddressBookContract {
    // ── Lifecycle ─────────────────────────────────────────────────────────────

    /// Initialise the contract.  Must be called exactly once.
    ///
    /// `admin` is granted exclusive write access to all entries.
    pub fn initialize(env: Env, admin: Address) {
        if env.storage().instance().has(&DataKey::Admin) {
            panic_with_error!(&env, AddressBookError::AlreadyInitialized);
        }
        env.storage().instance().set(&DataKey::Admin, &admin);
        Self::bump_instance(&env);
        events::emit_initialized(&env, admin);
    }

    // ── Entry management ──────────────────────────────────────────────────────

    /// Register or update the address for `name`.
    ///
    /// `name` must be 1–`MAX_NAME_LEN` bytes.  Callers should use
    /// lower-snake-case names (e.g. `"token_whitelist"`,
    /// `"reputation_registry"`) to avoid collisions.
    pub fn set_address(env: Env, admin: Address, name: String, address: Address) {
        admin.require_auth();
        Self::require_admin(&env, &admin);
        Self::validate_name(&env, &name);

        let key = DataKey::Entry(name.clone());
        env.storage().persistent().set(&key, &address);
        env.storage().persistent().extend_ttl(&key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        Self::bump_instance(&env);
        events::emit_address_set(&env, name, address, admin);
    }

    /// Remove the entry for `name`.  No-ops silently if the name is not in
    /// the book (idempotent; avoids races in deployment scripts).
    pub fn remove_address(env: Env, admin: Address, name: String) {
        admin.require_auth();
        Self::require_admin(&env, &admin);
        Self::validate_name(&env, &name);

        let key = DataKey::Entry(name.clone());
        if env.storage().persistent().has(&key) {
            env.storage().persistent().remove(&key);
        }
        Self::bump_instance(&env);
        events::emit_address_removed(&env, name, admin);
    }

    // ── Reads ─────────────────────────────────────────────────────────────────

    /// Return the address stored under `name`, or `None` if absent.
    pub fn get_address(env: Env, name: String) -> Option<Address> {
        Self::validate_name(&env, &name);
        env.storage().persistent().get(&DataKey::Entry(name))
    }

    /// Return the address stored under `name`.
    ///
    /// Panics with `NameNotFound` if the name has no entry — use this in
    /// contract initialisers or anywhere a missing dependency is a hard error.
    pub fn resolve(env: Env, name: String) -> Address {
        Self::validate_name(&env, &name);
        match env.storage().persistent().get(&DataKey::Entry(name)) {
            Some(addr) => addr,
            None => panic_with_error!(&env, AddressBookError::NameNotFound),
        }
    }

    // ── Admin ─────────────────────────────────────────────────────────────────

    /// Return the current admin.
    pub fn get_admin(env: Env) -> Address {
        Self::admin(&env)
    }

    /// Return the pending admin, if any.
    pub fn get_proposed_admin(env: Env) -> Option<Address> {
        env.storage().instance().get(&DataKey::ProposedAdmin)
    }

    /// Propose a new admin.  The transfer only takes effect when the
    /// proposed admin calls `accept_admin`.
    pub fn propose_admin(env: Env, admin: Address, proposed: Address) {
        admin.require_auth();
        Self::require_admin(&env, &admin);
        env.storage().instance().set(&DataKey::ProposedAdmin, &proposed);
        Self::bump_instance(&env);
        events::emit_admin_transfer_proposed(&env, admin, proposed);
    }

    /// Accept a pending admin transfer.  The caller must be the address
    /// previously named in `propose_admin`.
    pub fn accept_admin(env: Env, new_admin: Address) {
        new_admin.require_auth();
        let proposed: Address = env
            .storage()
            .instance()
            .get(&DataKey::ProposedAdmin)
            .unwrap_or_else(|| panic_with_error!(&env, AddressBookError::NoPendingAdminTransfer));
        if proposed != new_admin {
            panic_with_error!(&env, AddressBookError::NoPendingAdminTransfer);
        }
        let old_admin = Self::admin(&env);
        env.storage().instance().set(&DataKey::Admin, &new_admin);
        env.storage().instance().remove(&DataKey::ProposedAdmin);
        Self::bump_instance(&env);
        events::emit_admin_transferred(&env, old_admin, new_admin);
    }

    // ── Internal helpers ──────────────────────────────────────────────────────

    fn admin(env: &Env) -> Address {
        match env.storage().instance().get(&DataKey::Admin) {
            Some(a) => a,
            None => panic_with_error!(env, AddressBookError::NotInitialized),
        }
    }

    fn require_admin(env: &Env, caller: &Address) {
        if *caller != Self::admin(env) {
            panic_with_error!(env, AddressBookError::Unauthorized);
        }
    }

    fn validate_name(env: &Env, name: &String) {
        let len = name.len();
        if len == 0 || len > MAX_NAME_LEN {
            panic_with_error!(env, AddressBookError::InvalidName);
        }
    }

    fn bump_instance(env: &Env) {
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }
}
