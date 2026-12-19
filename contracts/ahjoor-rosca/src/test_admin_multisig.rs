#![cfg(test)]
use super::*;
use crate::errors::Error;
use soroban_sdk::{
    testutils::{Address as _, Events},
    Address, Env, IntoVal, Symbol, Vec,
};

struct Setup<'a> {
    env: Env,
    client: AhjoorContractClient<'a>,
    admin: Address,
}

fn setup<'a>() -> Setup<'a> {
    let env = Env::default();
    env.mock_all_auths();

    let contract_id = env.register(AhjoorContract, ());
    let client = AhjoorContractClient::new(&env, &contract_id);

    let admin = Address::generate(&env);
    let token = env
        .register_stellar_asset_contract_v2(admin.clone())
        .address();

    let mut members = Vec::new(&env);
    members.push_back(admin.clone());
    for _ in 0..2 {
        members.push_back(Address::generate(&env));
    }

    client.init(
        &admin,
        &members,
        &100,
        &token,
        &3_600,
        &RoscaConfig {
            strategy: PayoutStrategy::RoundRobin,
            custom_order: None,
            penalty_amount: 0,
            exit_penalty_bps: 0,
            collective_goal: None,
            member_goals: None,
            fee_bps: 0,
            fee_recipient: None,
            max_defaults: 3,
            grace_period_ledgers: 0,
            use_timestamp_schedule: false,
            round_duration_seconds: 0,
            max_members: None,
            skip_fee: 0,
            max_skips_per_cycle: 0,
            voting_mode: VotingMode::Equal,
            late_fee_bps: 0,
            grace_period_seconds: 0,
            auction_enabled: false,
            auction_window_ledgers: 0,
            randomize_payout_order: false,
            reserve_enabled: false,
            reserve_contribution_bps: 0,
        },
        &None,
    );

    Setup { env, client, admin }
}

fn has_event(env: &Env, topic: &str) -> bool {
    let expected = (Symbol::new(env, topic),).into_val(env);
    env.events().all().iter().any(|e| e.1 == expected)
}

const ACTION_UPDATE_FEE: u32 = 2;

#[test]
fn test_get_multisig_config_defaults_before_init() {
    let s = setup();

    let (co_admins, threshold) = s.client.get_multisig_config();
    assert_eq!(co_admins.len(), 0);
    assert_eq!(threshold, 1);
}

#[test]
fn test_init_multisig_stores_config() {
    let s = setup();
    let co_admins = Vec::from_array(
        &s.env,
        [Address::generate(&s.env), Address::generate(&s.env)],
    );

    s.client.init_multisig(&co_admins, &2);

    let (stored, threshold) = s.client.get_multisig_config();
    assert_eq!(stored, co_admins);
    assert_eq!(threshold, 2);
}

#[test]
#[should_panic(expected = "Invalid multisig threshold")]
fn test_init_multisig_rejects_zero_threshold() {
    let s = setup();
    let co_admins = Vec::from_array(&s.env, [Address::generate(&s.env)]);

    s.client.init_multisig(&co_admins, &0);
}

#[test]
#[should_panic(expected = "Invalid multisig threshold")]
fn test_init_multisig_rejects_threshold_above_signer_count() {
    let s = setup();
    // One co-admin plus the admin gives 2 signers; threshold 3 is unreachable.
    let co_admins = Vec::from_array(&s.env, [Address::generate(&s.env)]);

    s.client.init_multisig(&co_admins, &3);
}

#[test]
fn test_propose_executes_immediately_without_multisig() {
    let s = setup();

    // Default threshold is 1, so the single admin's proposal executes directly.
    s.client
        .propose_admin_action(&ACTION_UPDATE_FEE, &None, &Some(250));

    assert_eq!(s.client.get_fee_bps(), 250);
}

#[test]
fn test_propose_below_threshold_does_not_execute() {
    let s = setup();
    let co_admins = Vec::from_array(&s.env, [Address::generate(&s.env)]);
    s.client.init_multisig(&co_admins, &2);

    s.client
        .propose_admin_action(&ACTION_UPDATE_FEE, &None, &Some(250));

    // Threshold is 2, so the proposal is only announced and must not apply yet.
    assert_eq!(s.client.get_fee_bps(), 0);
    assert!(has_event(&s.env, "admin_action_proposed"));
    assert!(!has_event(&s.env, "admin_action_executed"));
}

#[test]
fn test_co_admin_approval_executes_action() {
    let s = setup();
    let co_admin = Address::generate(&s.env);
    let co_admins = Vec::from_array(&s.env, [co_admin.clone()]);
    s.client.init_multisig(&co_admins, &2);

    s.client.approve_admin_action(
        &co_admin,
        &ACTION_UPDATE_FEE,
        &None,
        &Some(300),
    );

    assert_eq!(s.client.get_fee_bps(), 300);
    assert!(has_event(&s.env, "admin_action_executed"));
}

#[test]
fn test_admin_can_approve_action() {
    let s = setup();
    let co_admins = Vec::from_array(&s.env, [Address::generate(&s.env)]);
    s.client.init_multisig(&co_admins, &2);

    s.client
        .approve_admin_action(&s.admin, &ACTION_UPDATE_FEE, &None, &Some(150));

    assert_eq!(s.client.get_fee_bps(), 150);
}

#[test]
fn test_non_signer_approval_rejected() {
    let s = setup();
    let co_admins = Vec::from_array(&s.env, [Address::generate(&s.env)]);
    s.client.init_multisig(&co_admins, &2);

    let outsider = Address::generate(&s.env);
    let res = s.client.try_approve_admin_action(
        &outsider,
        &ACTION_UPDATE_FEE,
        &None,
        &Some(300),
    );

    assert_eq!(res.unwrap_err().unwrap(), Error::NotACoAdmin.into());
    assert_eq!(s.client.get_fee_bps(), 0);
}
