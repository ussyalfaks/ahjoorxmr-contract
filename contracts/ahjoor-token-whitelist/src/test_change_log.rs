#![cfg(test)]
//! #1303: Paginated whitelist change log.
extern crate std;

use soroban_sdk::{
    testutils::{Address as _, Ledger},
    Address, BytesN, Env, String, Vec,
};

use crate::{
    MultisigAction, TokenWhitelistContract, TokenWhitelistContractClient, WhitelistAction,
    WhitelistChange,
};

struct Setup {
    env: Env,
    client: TokenWhitelistContractClient<'static>,
    contract: Address,
    admin: Address,
}

fn setup() -> Setup {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set_sequence_number(100);
    let contract = env.register(TokenWhitelistContract, ());
    let client = TokenWhitelistContractClient::new(&env, &contract);
    let admin = Address::generate(&env);
    client.initialize(&admin);
    Setup { env, client, contract, admin }
}

fn reason(env: &Env) -> BytesN<32> {
    BytesN::from_array(env, &[7u8; 32])
}

fn last(s: &Setup) -> WhitelistChange {
    let count = s.client.get_change_log_count();
    s.client.get_change_log(&(count - 1), &1).get(0).unwrap()
}

fn actions(log: &Vec<WhitelistChange>) -> std::vec::Vec<WhitelistAction> {
    log.iter().map(|e| e.action).collect()
}

#[test]
fn test_empty_log() {
    let s = setup();
    assert_eq!(s.client.get_change_log_count(), 0);
    assert_eq!(s.client.get_change_log(&0, &10).len(), 0);
}

#[test]
fn test_records_admin_lifecycle_in_order() {
    let s = setup();
    let token = Address::generate(&s.env);
    s.client.set_risk_tier(&s.admin, &2, &String::from_str(&s.env, "mid"), &100, &1_000);

    s.client.add_token(&s.admin, &token);
    s.env.ledger().set_sequence_number(101);
    s.client.assign_token_tier(&s.admin, &token, &2);
    s.client.suspend_token_timed(&s.admin, &token, &50, &reason(&s.env));
    s.client.extend_token_suspension(&s.admin, &token, &10);
    s.client.lift_token_suspension(&s.admin, &token);
    s.client.deprecate_token(&s.admin, &token, &1_000, &None);
    s.client.undeprecate_token(&s.admin, &token);
    s.env.ledger().set_sequence_number(105);
    s.client.remove_token(&s.admin, &token);

    let log = s.client.get_change_log(&0, &50);
    assert_eq!(
        actions(&log),
        std::vec![
            WhitelistAction::Added,
            WhitelistAction::TierAssigned(2),
            WhitelistAction::Suspended,
            WhitelistAction::SuspensionExtended,
            WhitelistAction::SuspensionLifted,
            WhitelistAction::Deprecated,
            WhitelistAction::Undeprecated,
            WhitelistAction::Removed,
        ]
    );
    for (i, entry) in log.iter().enumerate() {
        assert_eq!(entry.id, i as u32);
        assert_eq!(entry.token, token);
        assert_eq!(entry.actor, s.admin);
    }
    assert_eq!(log.get(0).unwrap().ledger, 100);
    assert_eq!(log.get(1).unwrap().ledger, 101);
    assert_eq!(log.get(7).unwrap().ledger, 105);
    assert_eq!(s.client.get_change_log_count(), 8);
}

#[test]
fn test_batch_add_logs_each_token() {
    let s = setup();
    let mut tokens = Vec::new(&s.env);
    for _ in 0..3 {
        tokens.push_back(Address::generate(&s.env));
    }
    s.client.batch_add_tokens(&s.admin, &tokens);

    let log = s.client.get_change_log(&0, &50);
    assert_eq!(log.len(), 3);
    for (i, entry) in log.iter().enumerate() {
        assert_eq!(entry.action, WhitelistAction::Added);
        assert_eq!(entry.token, tokens.get(i as u32).unwrap());
    }
}

#[test]
fn test_guardian_suspension_records_guardian_as_actor() {
    let s = setup();
    let token = Address::generate(&s.env);
    let guardian = Address::generate(&s.env);
    s.client.add_token(&s.admin, &token);
    s.client.set_guardian(&s.admin, &Some(guardian.clone()));
    s.client.set_guardian_suspension_cap(&s.admin, &100);

    s.client.guardian_suspend_token(&guardian, &token, &reason(&s.env));

    let entry = last(&s);
    assert_eq!(entry.action, WhitelistAction::Suspended);
    assert_eq!(entry.actor, guardian);
}

#[test]
fn test_multisig_changes_record_contract_as_actor() {
    let s = setup();
    let signer = Address::generate(&s.env);
    let mut signers = Vec::new(&s.env);
    signers.push_back(signer.clone());
    s.client.init_multisig(&s.admin, &signers, &1);
    s.client.set_risk_tier(&s.admin, &3, &String::from_str(&s.env, "high"), &10, &100);
    let token = Address::generate(&s.env);

    s.client.propose_whitelist_change(&signer, &MultisigAction::AddToken(token.clone()));
    let added = last(&s);
    assert_eq!(added.action, WhitelistAction::Added);
    assert_eq!(added.actor, s.contract);

    s.client.propose_whitelist_change(&signer, &MultisigAction::AssignTier(token.clone(), 3));
    let tier = last(&s);
    assert_eq!(tier.action, WhitelistAction::TierAssigned(3));
    assert_eq!(tier.actor, s.contract);
}

#[test]
fn test_lazy_sunset_is_logged() {
    let s = setup();
    let token = Address::generate(&s.env);
    s.client.add_token(&s.admin, &token);
    s.client.deprecate_token(&s.admin, &token, &200, &None);

    s.env.ledger().set_sequence_number(200);
    assert!(!s.client.is_whitelisted(&token));

    let entry = last(&s);
    assert_eq!(entry.action, WhitelistAction::Sunset);
    assert_eq!(entry.token, token);
    assert_eq!(entry.actor, s.contract);
    assert_eq!(entry.ledger, 200);
}

#[test]
fn test_timelocked_removal_records_requester() {
    let s = setup();
    let token = Address::generate(&s.env);
    s.client.add_token(&s.admin, &token);
    s.client.schedule_token_removal(&s.admin, &token, &10, &reason(&s.env));
    s.env.ledger().set_sequence_number(110);

    s.client.execute_token_removal(&token);

    let entry = last(&s);
    assert_eq!(entry.action, WhitelistAction::Removed);
    assert_eq!(entry.actor, s.admin);
}

#[test]
fn test_failed_change_is_not_logged() {
    let s = setup();
    let token = Address::generate(&s.env);
    s.client.add_token(&s.admin, &token);
    assert!(s.client.try_add_token(&s.admin, &token).is_err());
    assert_eq!(s.client.get_change_log_count(), 1);
}

#[test]
fn test_pagination() {
    let s = setup();
    for _ in 0..60 {
        s.client.add_token(&s.admin, &Address::generate(&s.env));
    }
    assert_eq!(s.client.get_change_log_count(), 60);

    // `limit` is capped at 50.
    let first = s.client.get_change_log(&0, &100);
    assert_eq!(first.len(), 50);
    assert_eq!(first.get(0).unwrap().id, 0);
    assert_eq!(first.get(49).unwrap().id, 49);

    let rest = s.client.get_change_log(&50, &50);
    assert_eq!(rest.len(), 10);
    assert_eq!(rest.get(0).unwrap().id, 50);
    assert_eq!(rest.get(9).unwrap().id, 59);

    let window = s.client.get_change_log(&10, &5);
    let ids: std::vec::Vec<u32> = window.iter().map(|e| e.id).collect();
    assert_eq!(ids, std::vec![10, 11, 12, 13, 14]);

    assert_eq!(s.client.get_change_log(&60, &10).len(), 0);
    assert_eq!(s.client.get_change_log(&u32::MAX, &10).len(), 0);
    assert_eq!(s.client.get_change_log(&0, &0).len(), 0);
}
