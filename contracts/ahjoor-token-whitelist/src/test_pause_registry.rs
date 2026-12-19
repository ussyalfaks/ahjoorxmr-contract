#![cfg(test)]
//! #1298: token-whitelist respects the protocol-wide pause registry.
use crate::{Error, TokenWhitelistContract, TokenWhitelistContractClient};
use soroban_sdk::{
    contract, contractimpl, contracttype, testutils::Address as _, Address, BytesN, Env,
};

#[contracttype]
enum MockKey {
    Paused,
}

/// Minimal stand-in for `ahjoor-pause-registry`: only `is_paused` matters.
#[contract]
pub struct MockPauseRegistry;

#[contractimpl]
impl MockPauseRegistry {
    pub fn set_paused(env: Env, paused: bool) {
        env.storage().instance().set(&MockKey::Paused, &paused);
    }

    pub fn is_paused(env: Env) -> bool {
        env.storage().instance().get(&MockKey::Paused).unwrap_or(false)
    }
}

struct Setup<'a> {
    env: Env,
    admin: Address,
    client: TokenWhitelistContractClient<'a>,
    registry: MockPauseRegistryClient<'a>,
}

fn setup<'a>() -> Setup<'a> {
    let env = Env::default();
    env.mock_all_auths();
    let admin = Address::generate(&env);
    let id = env.register(TokenWhitelistContract, ());
    let client = TokenWhitelistContractClient::new(&env, &id);
    client.initialize(&admin);
    let reg_id = env.register(MockPauseRegistry, ());
    let registry = MockPauseRegistryClient::new(&env, &reg_id);
    client.set_pause_registry(&admin, &Some(reg_id));
    Setup { env, admin, client, registry }
}

#[test]
fn test_pause_registry_unset_by_default() {
    let env = Env::default();
    env.mock_all_auths();
    let admin = Address::generate(&env);
    let id = env.register(TokenWhitelistContract, ());
    let client = TokenWhitelistContractClient::new(&env, &id);
    client.initialize(&admin);
    assert_eq!(client.get_pause_registry(), None);
    assert!(!client.is_globally_paused());
    client.add_token(&admin, &Address::generate(&env));
}

#[test]
fn test_set_and_clear_pause_registry() {
    let s = setup();
    assert_eq!(s.client.get_pause_registry(), Some(s.registry.address.clone()));
    s.client.set_pause_registry(&s.admin, &None);
    assert_eq!(s.client.get_pause_registry(), None);
}

#[test]
#[should_panic(expected = "Unauthorized")]
fn test_set_pause_registry_requires_admin() {
    let s = setup();
    let stranger = Address::generate(&s.env);
    s.client.set_pause_registry(&stranger, &None);
}

#[test]
fn test_state_changes_blocked_while_globally_paused() {
    let s = setup();
    let token = Address::generate(&s.env);
    s.client.add_token(&s.admin, &token);

    s.registry.set_paused(&true);
    assert!(s.client.is_globally_paused());

    let new_token = Address::generate(&s.env);
    assert_eq!(
        s.client.try_add_token(&s.admin, &new_token),
        Err(Ok(Error::ProtocolPaused.into()))
    );
    assert_eq!(
        s.client.try_remove_token(&s.admin, &token),
        Err(Ok(Error::ProtocolPaused.into()))
    );
    assert_eq!(
        s.client.try_suspend_token_timed(&s.admin, &token, &100u32, &BytesN::from_array(&s.env, &[1u8; 32])),
        Err(Ok(Error::ProtocolPaused.into()))
    );
    assert_eq!(
        s.client.try_record_token_volume(&token, &10i128),
        Err(Ok(Error::ProtocolPaused.into()))
    );
    assert_eq!(
        s.client.try_propose_admin(&s.admin, &Address::generate(&s.env)),
        Err(Ok(Error::ProtocolPaused.into()))
    );
}

#[test]
fn test_read_only_checks_work_while_globally_paused() {
    let s = setup();
    let token = Address::generate(&s.env);
    s.client.add_token(&s.admin, &token);
    let version = s.client.get_whitelist_version();

    s.registry.set_paused(&true);

    assert!(s.client.is_whitelisted(&token));
    assert!(s.client.is_token_allowed(&token));
    assert!(s.client.is_token_allowed_for_new(&token));
    assert_eq!(s.client.get_whitelist_version(), version);
    assert_eq!(s.client.get_admin(), s.admin);
    assert_eq!(s.client.get_whitelisted_tokens(&0u32, &10u32).len(), 1);
}

#[test]
fn test_state_changes_resume_after_global_unpause() {
    let s = setup();
    s.registry.set_paused(&true);
    let token = Address::generate(&s.env);
    assert!(s.client.try_add_token(&s.admin, &token).is_err());

    s.registry.set_paused(&false);
    s.client.add_token(&s.admin, &token);
    assert!(s.client.is_whitelisted(&token));
}

#[test]
fn test_admin_can_detach_registry_while_paused() {
    let s = setup();
    s.registry.set_paused(&true);
    s.client.set_pause_registry(&s.admin, &None);
    assert!(!s.client.is_globally_paused());
    let token = Address::generate(&s.env);
    s.client.add_token(&s.admin, &token);
    assert!(s.client.is_whitelisted(&token));
}
