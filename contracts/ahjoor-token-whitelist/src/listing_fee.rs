//! Listing application fee (#1299).
//!
//! The admin may require a non-refundable fee, paid in a configurable token,
//! to open a listing proposal with `propose_token_listing`. The fee covers
//! review costs and is transferred straight from the proposer to the
//! configured treasury when the proposal is created, whatever its outcome.
//! Curators can be exempted. No fee is charged while none is configured.

use soroban_sdk::{contractevent, contracttype, Address};

/// Fee charged to open a listing proposal.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ListingFeeConfig {
    /// Token the fee is paid in.
    pub token: Address,
    /// Fee per proposal, in `token` units. Always positive.
    pub amount: i128,
    /// Recipient of every collected fee.
    pub treasury: Address,
    /// When `true`, curators propose without paying the fee.
    pub curators_exempt: bool,
}

#[contracttype]
#[derive(Clone)]
pub enum ListingFeeKey {
    /// ListingFeeConfig — absent when no fee is charged (instance).
    ListingFeeConfig,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ListingFeeSet {
    pub token: Address,
    pub amount: i128,
    pub treasury: Address,
    pub curators_exempt: bool,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ListingFeeCleared {
    pub admin: Address,
}

#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ListingFeeCollected {
    #[topic]
    pub proposal_id: u32,
    pub proposer: Address,
    pub token: Address,
    pub amount: i128,
    pub treasury: Address,
}
