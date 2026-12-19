use soroban_sdk::{contractevent, Address, Env, String};

// ── Initialisation ────────────────────────────────────────────────────────────

#[contractevent]
#[derive(Clone, Debug)]
pub struct AddressBookInitialized {
    pub admin: Address,
}

pub fn emit_initialized(e: &Env, admin: Address) {
    AddressBookInitialized { admin }.publish(e);
}

// ── Entry mutations ───────────────────────────────────────────────────────────

/// Emitted when an entry is added or its address is updated.
#[contractevent]
#[derive(Clone, Debug)]
pub struct AddressSet {
    pub name: String,
    pub address: Address,
    pub admin: Address,
}

pub fn emit_address_set(e: &Env, name: String, address: Address, admin: Address) {
    AddressSet { name, address, admin }.publish(e);
}

/// Emitted when an entry is removed from the book.
#[contractevent]
#[derive(Clone, Debug)]
pub struct AddressRemoved {
    pub name: String,
    pub admin: Address,
}

pub fn emit_address_removed(e: &Env, name: String, admin: Address) {
    AddressRemoved { name, admin }.publish(e);
}

// ── Admin transfer ────────────────────────────────────────────────────────────

#[contractevent]
#[derive(Clone, Debug)]
pub struct AdminTransferProposed {
    pub current_admin: Address,
    pub proposed_admin: Address,
}

pub fn emit_admin_transfer_proposed(e: &Env, current_admin: Address, proposed_admin: Address) {
    AdminTransferProposed { current_admin, proposed_admin }.publish(e);
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct AdminTransferred {
    pub old_admin: Address,
    pub new_admin: Address,
}

pub fn emit_admin_transferred(e: &Env, old_admin: Address, new_admin: Address) {
    AdminTransferred { old_admin, new_admin }.publish(e);
}
