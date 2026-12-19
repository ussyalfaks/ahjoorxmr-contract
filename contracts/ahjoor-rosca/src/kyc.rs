//! Optional KYC gate on joining a group. When an attestation issuer is
//! configured, a member can only be added if the issuer attests them as
//! identity-verified. Groups without an issuer are unaffected.

use crate::errors::ExtError4;
use crate::DataKey6;
use soroban_sdk::{contractclient, panic_with_error, Address, Env};

/// Minimal interface of an approved KYC attestation issuer.
#[contractclient(name = "KycIssuerClient")]
pub trait KycIssuerInterface {
    /// Returns true if the issuer currently attests `member` as verified.
    fn is_attested(env: Env, member: Address) -> bool;
}

pub(crate) fn issuer(env: &Env) -> Option<Address> {
    env.storage().instance().get(&DataKey6::KycIssuer)
}

pub(crate) fn set_issuer(env: &Env, issuer: &Option<Address>) {
    match issuer {
        Some(addr) => env.storage().instance().set(&DataKey6::KycIssuer, addr),
        None => env.storage().instance().remove(&DataKey6::KycIssuer),
    }
}

/// Panics with `KycAttestationRequired` if the group has an attestation
/// issuer and it does not attest `member`. A no-op when no issuer is set.
pub(crate) fn require_attested(env: &Env, member: &Address) {
    if let Some(addr) = issuer(env) {
        let client = KycIssuerClient::new(env, &addr);
        if !client.is_attested(member) {
            panic_with_error!(env, ExtError4::KycAttestationRequired);
        }
    }
}
