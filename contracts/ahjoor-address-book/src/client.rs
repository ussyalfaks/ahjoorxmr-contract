use soroban_sdk::{contractclient, Address, Env, String};

/// Cross-contract interface for the address book.
#[allow(dead_code)]
///
/// Other contracts that need to resolve well-known names should depend on this
/// crate with `default-features = false` (omits the deployable contract
/// implementation) and use `AddressBookClient`.
#[contractclient(name = "AddressBookClient")]
pub trait AddressBookInterface {
    /// Returns the address registered under `name`, or `None` if the name is
    /// not in the book.
    fn get_address(env: Env, name: String) -> Option<Address>;

    /// Returns the address registered under `name`.  Panics if the name has
    /// no entry — intended for callers that treat a missing dependency as a
    /// hard failure at startup / initialisation time.
    fn resolve(env: Env, name: String) -> Address;

    /// Returns the current admin.
    fn get_admin(env: Env) -> Address;

    /// Returns the pending admin, if an admin transfer has been proposed.
    fn get_proposed_admin(env: Env) -> Option<Address>;
}
