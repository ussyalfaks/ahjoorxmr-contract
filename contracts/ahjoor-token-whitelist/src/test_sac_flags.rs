#![cfg(test)]
//! #1304: Clawback / auth-required flags of SAC tokens.
extern crate std;

use soroban_sdk::{
    testutils::{Address as _, Events, IssuerFlags, StellarAssetIssuer},
    Address, Env, String, Symbol, TryFromVal,
};

use crate::{SacAssetFlags, TokenWhitelistContract, TokenWhitelistContractClient};

struct Setup {
    env: Env,
    client: TokenWhitelistContractClient<'static>,
    admin: Address,
    sac: Address,
    issuer: Address,
    issuer_account: StellarAssetIssuer,
}

fn setup() -> Setup {
    let env = Env::default();
    env.mock_all_auths();
    let id = env.register(TokenWhitelistContract, ());
    let client = TokenWhitelistContractClient::new(&env, &id);
    let admin = Address::generate(&env);
    client.initialize(&admin);
    // SAC for asset `aaa`; its issuer account exists on the test ledger.
    let sac_contract = env.register_stellar_asset_contract_v2(admin.clone());
    let issuer_account = sac_contract.issuer();
    Setup {
        env,
        client,
        admin,
        sac: sac_contract.address(),
        issuer: issuer_account.address(),
        issuer_account,
    }
}

fn clawback_flags() -> SacAssetFlags {
    SacAssetFlags { auth_revocable: true, clawback_enabled: true, ..Default::default() }
}

fn list(s: &Setup, flags: &SacAssetFlags, allow_clawback: bool) {
    s.client.add_sac_token(
        &s.admin,
        &s.sac,
        &String::from_str(&s.env, "aaa"),
        &s.issuer,
        flags,
        &allow_clawback,
    );
}

fn count_events(env: &Env, name: &str) -> u32 {
    let wanted = Symbol::new(env, name);
    env.events()
        .all()
        .iter()
        .filter(|(_, topics, _)| {
            topics
                .get(0)
                .and_then(|t| Symbol::try_from_val(env, &t).ok())
                .map(|s| s == wanted)
                .unwrap_or(false)
        })
        .count() as u32
}

// ── Recording and views ─────────────────────────────────────────────────────

#[test]
fn test_plain_asset_flags_recorded() {
    let s = setup();
    list(&s, &SacAssetFlags::default(), false);
    assert_eq!(count_events(&s.env, "sac_asset_flags_recorded"), 1);
    assert_eq!(s.client.get_sac_asset_flags(&s.sac), Some(SacAssetFlags::default()));
    assert!(s.client.is_whitelisted(&s.sac));
}

#[test]
fn test_clawback_flags_recorded_and_exposed() {
    let s = setup();
    s.issuer_account.set_flag(IssuerFlags::RevocableFlag);
    s.issuer_account.set_flag(IssuerFlags::ClawbackEnabledFlag);
    list(&s, &clawback_flags(), false);

    let flags = s.client.get_sac_asset_flags(&s.sac).unwrap();
    assert!(flags.clawback_enabled);
    assert!(flags.auth_revocable);
    assert!(!flags.auth_required);
}

#[test]
fn test_auth_required_flag_matching_ledger_accepted() {
    let s = setup();
    s.issuer_account.set_flag(IssuerFlags::RequiredFlag);
    let flags = SacAssetFlags { auth_required: true, ..Default::default() };
    list(&s, &flags, false);
    assert_eq!(s.client.get_sac_asset_flags(&s.sac), Some(flags));
}

#[test]
fn test_flags_none_for_address_only_listing() {
    let s = setup();
    let token = Address::generate(&s.env);
    s.client.add_token(&s.admin, &token);
    assert_eq!(s.client.get_sac_asset_flags(&token), None);
}

#[test]
fn test_remove_token_clears_flags() {
    let s = setup();
    list(&s, &SacAssetFlags::default(), false);
    s.client.remove_token(&s.admin, &s.sac);
    assert_eq!(s.client.get_sac_asset_flags(&s.sac), None);
}

// ── Clawback opt-in ─────────────────────────────────────────────────────────

#[test]
fn test_opt_in_not_required_by_default() {
    let s = setup();
    assert!(!s.client.get_require_clawback_opt_in());
    list(&s, &clawback_flags(), false);
    assert!(s.client.is_whitelisted(&s.sac));
}

#[test]
fn test_set_require_clawback_opt_in() {
    let s = setup();
    s.client.set_require_clawback_opt_in(&s.admin, &true);
    assert_eq!(count_events(&s.env, "clawback_opt_in_requirement_set"), 1);
    assert!(s.client.get_require_clawback_opt_in());
    s.client.set_require_clawback_opt_in(&s.admin, &false);
    assert!(!s.client.get_require_clawback_opt_in());
}

#[test]
#[should_panic(expected = "Error(Contract, #28)")]
fn test_clawback_asset_rejected_without_opt_in_when_required() {
    let s = setup();
    s.client.set_require_clawback_opt_in(&s.admin, &true);
    list(&s, &clawback_flags(), false);
}

#[test]
fn test_clawback_asset_listed_with_explicit_opt_in() {
    let s = setup();
    s.client.set_require_clawback_opt_in(&s.admin, &true);
    list(&s, &clawback_flags(), true);
    assert!(s.client.is_whitelisted(&s.sac));
    assert!(s.client.get_sac_asset_flags(&s.sac).unwrap().clawback_enabled);
}

#[test]
fn test_non_clawback_asset_needs_no_opt_in() {
    let s = setup();
    s.client.set_require_clawback_opt_in(&s.admin, &true);
    list(&s, &SacAssetFlags { auth_revocable: true, ..Default::default() }, false);
    assert!(s.client.is_whitelisted(&s.sac));
}

#[test]
fn test_rejected_listing_leaves_no_state() {
    let s = setup();
    s.client.set_require_clawback_opt_in(&s.admin, &true);
    let result = s.client.try_add_sac_token(
        &s.admin,
        &s.sac,
        &String::from_str(&s.env, "aaa"),
        &s.issuer,
        &clawback_flags(),
        &false,
    );
    assert!(result.is_err());
    assert!(!s.client.is_whitelisted(&s.sac));
    assert_eq!(s.client.get_sac_asset_flags(&s.sac), None);
    assert_eq!(s.client.get_change_log_count(), 0);
}

#[test]
#[should_panic(expected = "Unauthorized: caller is not admin")]
fn test_set_require_clawback_opt_in_non_admin_rejected() {
    let s = setup();
    s.client.set_require_clawback_opt_in(&Address::generate(&s.env), &true);
}

// ── Flag validation ─────────────────────────────────────────────────────────

#[test]
#[should_panic(expected = "Error(Contract, #29)")]
fn test_clawback_without_revocable_rejected() {
    let s = setup();
    list(&s, &SacAssetFlags { clawback_enabled: true, ..Default::default() }, true);
}

#[test]
#[should_panic(expected = "Error(Contract, #30)")]
fn test_undeclared_auth_required_rejected() {
    let s = setup();
    s.issuer_account.set_flag(IssuerFlags::RequiredFlag);
    list(&s, &SacAssetFlags::default(), false);
}

#[test]
#[should_panic(expected = "Error(Contract, #30)")]
fn test_falsely_declared_auth_required_rejected() {
    let s = setup();
    list(&s, &SacAssetFlags { auth_required: true, ..Default::default() }, false);
}
