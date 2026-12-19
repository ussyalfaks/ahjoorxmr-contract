//! Client-side view of the global `ahjoor-pause-registry` contract.
//!
//! Each Ahjoor contract stores an optional registry address and calls
//! [`is_globally_paused`] from its local `require_not_paused` guard, so a
//! single `pause_all` on the registry halts state changes everywhere.

use soroban_sdk::{contractclient, Address, Env};

#[contractclient(name = "PauseRegistryClient")]
pub trait PauseRegistryInterface {
    /// `true` while the guardian multisig has the whole protocol paused.
    fn is_paused(env: Env) -> bool;
    /// `true` while the guardian multisig has `contract` paused.
    fn is_contract_paused(env: Env, contract: Address) -> bool;
}

/// Returns `true` when `registry` is configured and either the whole protocol
/// or `contract` specifically is paused. An unset registry never pauses
/// anything.
pub fn is_paused_for(env: &Env, registry: Option<Address>, contract: &Address) -> bool {
    match registry {
        Some(addr) => {
            let client = PauseRegistryClient::new(env, &addr);
            client.is_paused() || client.is_contract_paused(contract)
        }
        None => false,
    }
}

/// Returns `true` when `registry` is configured and reports a global or a
/// scoped pause for the calling contract.
pub fn is_globally_paused(env: &Env, registry: Option<Address>) -> bool {
    is_paused_for(env, registry, &env.current_contract_address())
}
