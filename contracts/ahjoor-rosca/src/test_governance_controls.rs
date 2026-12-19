#![cfg(test)]
//! Tests for admin rotation (#1293), open-proposal limits (#1295) and
//! refundable proposal deposits (#1296).
use super::*;
use crate::errors::ExtError5;
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token, Address, BytesN, Env, String, Vec,
};

struct Setup<'a> {
    env: Env,
    client: AhjoorContractClient<'a>,
    admin: Address,
    token: Address,
    members: Vec<Address>,
}

/// `member_count` members; the admin is members[0].
fn setup<'a>(member_count: u32) -> Setup<'a> {
    let env = Env::default();
    env.mock_all_auths();

    let contract_id = env.register(AhjoorContract, ());
    let client = AhjoorContractClient::new(&env, &contract_id);

    let admin = Address::generate(&env);
    let token = env
        .register_stellar_asset_contract_v2(admin.clone())
        .address();
    let token_admin = token::StellarAssetClient::new(&env, &token);

    let mut members = Vec::new(&env);
    members.push_back(admin.clone());
    for _ in 1..member_count {
        members.push_back(Address::generate(&env));
    }
    for m in members.iter() {
        token_admin.mint(&m, &10_000);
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
            max_members: Some(member_count),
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

    Setup {
        env,
        client,
        admin,
        token,
        members,
    }
}

fn propose(s: &Setup, creator: &Address) -> u32 {
    s.client.propose_contribution_change(creator, &150, &100)
}

fn end_voting(s: &Setup) {
    let t = s.env.ledger().timestamp();
    s.env.ledger().set_timestamp(t + 101);
}

fn balance(s: &Setup, who: &Address) -> i128 {
    token::Client::new(&s.env, &s.token).balance(who)
}

fn reward_pool(s: &Setup) -> i128 {
    s.env.as_contract(&s.client.address, || {
        s.env
            .storage()
            .instance()
            .get(&DataKey::RewardPool)
            .unwrap_or(0i128)
    })
}

/// Every active member contributes once per round for a full cycle.
fn run_cycle(s: &Setup) {
    let members = s.client.get_group_info().members;
    for _ in 0..members.len() {
        for m in members.iter() {
            s.client.contribute(&m, &s.token, &100);
        }
    }
}

// ── #1295: open-proposal limit ───────────────────────────────────────────────

#[test]
fn proposal_limit_defaults_to_unlimited() {
    let s = setup(3);
    let m = s.members.get(1).unwrap();
    assert_eq!(s.client.get_max_open_proposals(), 0);
    for _ in 0..5 {
        s.client.create_proposal(
            &m,
            &ProposalType::RuleChange,
            &String::from_str(&s.env, "x"),
            &m,
            &100,
            &Some(10),
        );
    }
    assert_eq!(s.client.get_open_proposal_count(&m), 5);
}

#[test]
fn proposal_limit_rejects_past_cap_with_typed_error() {
    let s = setup(3);
    let m = s.members.get(1).unwrap();
    s.client.set_max_open_proposals(&s.admin, &2);
    propose(&s, &m);
    s.client.create_proposal(
        &m,
        &ProposalType::RuleChange,
        &String::from_str(&s.env, "x"),
        &m,
        &100,
        &Some(10),
    );
    let res = s.client.try_create_proposal(
        &m,
        &ProposalType::RuleChange,
        &String::from_str(&s.env, "x"),
        &m,
        &100,
        &Some(10),
    );
    assert_eq!(res, Err(Ok(ExtError5::TooManyOpenProposals.into())));

    // The cap is per member: another member can still propose.
    let other = s.members.get(2).unwrap();
    propose(&s, &other);
    assert_eq!(s.client.get_open_proposal_count(&other), 1);
}

#[test]
fn proposal_limit_frees_slot_when_executed() {
    let s = setup(3);
    let m = s.members.get(1).unwrap();
    s.client.set_max_open_proposals(&s.admin, &1);
    let id = propose(&s, &m);
    for v in s.members.iter() {
        s.client.vote_on_proposal(&v, &id, &true);
    }
    end_voting(&s);
    s.client.execute_proposal(&id);
    assert_eq!(
        s.client.get_proposal(&id).unwrap().status,
        ProposalStatus::Executed
    );
    assert_eq!(s.client.get_open_proposal_count(&m), 0);
    s.client.create_proposal(
        &m,
        &ProposalType::RuleChange,
        &String::from_str(&s.env, "x"),
        &m,
        &100,
        &Some(10),
    );
}

#[test]
fn proposal_limit_frees_slot_when_failed() {
    let s = setup(3);
    let m = s.members.get(1).unwrap();
    s.client.set_max_open_proposals(&s.admin, &1);
    let id = propose(&s, &m);
    for v in s.members.iter() {
        s.client.vote_on_proposal(&v, &id, &false);
    }
    end_voting(&s);
    s.client.execute_proposal(&id);
    assert_eq!(
        s.client.get_proposal(&id).unwrap().status,
        ProposalStatus::Rejected
    );
    assert_eq!(s.client.get_open_proposal_count(&m), 0);
    propose(&s, &m);
}

#[test]
fn proposal_limit_frees_slot_when_expired() {
    let s = setup(3);
    let m = s.members.get(1).unwrap();
    s.client.set_max_open_proposals(&s.admin, &1);
    let id = propose(&s, &m);
    // Nobody votes: quorum is never reached.
    end_voting(&s);
    s.client.execute_proposal(&id);
    assert_eq!(s.client.get_open_proposal_count(&m), 0);
    propose(&s, &m);
}

#[test]
fn set_max_open_proposals_requires_admin() {
    let s = setup(3);
    let m = s.members.get(1).unwrap();
    let res = s.client.try_set_max_open_proposals(&m, &1);
    assert!(res.is_err());
}

// ── #1296: refundable proposal deposit ───────────────────────────────────────

#[test]
fn deposit_is_collected_on_create() {
    let s = setup(3);
    let m = s.members.get(1).unwrap();
    s.client.set_proposal_deposit(&s.admin, &50);
    assert_eq!(s.client.get_proposal_deposit_amount(), 50);

    let id = propose(&s, &m);
    assert_eq!(balance(&s, &m), 10_000 - 50);
    let dep = s.client.get_proposal_deposit(&id).unwrap();
    assert_eq!(dep.depositor, m);
    assert_eq!(dep.amount, 50);
}

#[test]
fn deposit_refunded_when_proposal_passes() {
    let s = setup(3);
    let m = s.members.get(1).unwrap();
    s.client.set_proposal_deposit(&s.admin, &50);
    let id = propose(&s, &m);
    for v in s.members.iter() {
        s.client.vote_on_proposal(&v, &id, &true);
    }
    end_voting(&s);
    s.client.execute_proposal(&id);
    assert_eq!(balance(&s, &m), 10_000);
    assert!(s.client.get_proposal_deposit(&id).is_none());
    assert_eq!(reward_pool(&s), 0);
}

#[test]
fn deposit_refunded_when_proposal_reaches_quorum_but_fails() {
    let s = setup(3);
    let m = s.members.get(1).unwrap();
    s.client.set_proposal_deposit(&s.admin, &50);
    let id = propose(&s, &m);
    for v in s.members.iter() {
        s.client.vote_on_proposal(&v, &id, &false);
    }
    end_voting(&s);
    s.client.execute_proposal(&id);
    assert_eq!(balance(&s, &m), 10_000);
    assert_eq!(reward_pool(&s), 0);
}

#[test]
fn deposit_forfeited_to_pool_without_quorum() {
    let s = setup(3);
    let m = s.members.get(1).unwrap();
    s.client.set_proposal_deposit(&s.admin, &50);
    let id = propose(&s, &m);
    end_voting(&s);
    s.client.execute_proposal(&id);
    assert_eq!(balance(&s, &m), 10_000 - 50);
    assert_eq!(balance(&s, &s.client.address), 50);
    assert_eq!(reward_pool(&s), 50);
    assert!(s.client.get_proposal_deposit(&id).is_none());
}

#[test]
fn deposit_rejects_negative_amount() {
    let s = setup(3);
    let res = s.client.try_set_proposal_deposit(&s.admin, &-1);
    assert_eq!(res, Err(Ok(ExtError5::InvalidProposalDeposit.into())));
}

#[test]
fn no_deposit_by_default() {
    let s = setup(3);
    let m = s.members.get(1).unwrap();
    let id = propose(&s, &m);
    assert_eq!(balance(&s, &m), 10_000);
    assert!(s.client.get_proposal_deposit(&id).is_none());
}

// ── #1293: admin rotation ────────────────────────────────────────────────────

#[test]
fn admin_rotates_each_cycle_in_member_order() {
    let s = setup(3);
    s.client.enable_admin_rotation(&s.admin, &None);
    assert_eq!(s.client.get_admin_rotation_order(), Some(s.members.clone()));

    run_cycle(&s);
    assert_eq!(s.client.get_admin(), s.members.get(1).unwrap());
    run_cycle(&s);
    assert_eq!(s.client.get_admin(), s.members.get(2).unwrap());
    run_cycle(&s);
    assert_eq!(s.client.get_admin(), s.members.get(0).unwrap());
}

#[test]
fn admin_rotation_follows_custom_order() {
    let s = setup(3);
    let order = Vec::from_array(
        &s.env,
        [
            s.members.get(0).unwrap(),
            s.members.get(2).unwrap(),
            s.members.get(1).unwrap(),
        ],
    );
    s.client.enable_admin_rotation(&s.admin, &Some(order));
    run_cycle(&s);
    assert_eq!(s.client.get_admin(), s.members.get(2).unwrap());
    run_cycle(&s);
    assert_eq!(s.client.get_admin(), s.members.get(1).unwrap());
}

#[test]
fn admin_rotation_skips_banned_and_removed_members() {
    let s = setup(4);
    s.client.enable_admin_rotation(&s.admin, &None);
    let removed = s.members.get(1).unwrap();
    s.client.remove_member(&removed);
    s.client
        .ban_member(&0, &removed, &BytesN::from_array(&s.env, &[1u8; 32]));

    run_cycle(&s);
    assert_eq!(s.client.get_admin(), s.members.get(2).unwrap());
}

#[test]
fn admin_rotation_off_by_default() {
    let s = setup(3);
    run_cycle(&s);
    assert_eq!(s.client.get_admin(), s.admin);
    assert_eq!(s.client.get_admin_rotation_order(), None);
}

#[test]
fn admin_rotation_only_at_creation() {
    let s = setup(3);
    s.client
        .contribute(&s.members.get(0).unwrap(), &s.token, &100);
    let res = s.client.try_enable_admin_rotation(&s.admin, &None);
    assert_eq!(res, Err(Ok(ExtError5::AdminRotationGroupStarted.into())));
}

#[test]
fn admin_rotation_rejects_invalid_order() {
    let s = setup(3);
    let outsider = Address::generate(&s.env);
    let res = s
        .client
        .try_enable_admin_rotation(&s.admin, &Some(Vec::from_array(&s.env, [outsider])));
    assert_eq!(res, Err(Ok(ExtError5::InvalidAdminRotationOrder.into())));

    let m = s.members.get(1).unwrap();
    let res = s
        .client
        .try_enable_admin_rotation(&s.admin, &Some(Vec::from_array(&s.env, [m.clone(), m])));
    assert_eq!(res, Err(Ok(ExtError5::InvalidAdminRotationOrder.into())));
}

#[test]
fn admin_rotation_cannot_be_enabled_twice() {
    let s = setup(3);
    s.client.enable_admin_rotation(&s.admin, &None);
    let res = s.client.try_enable_admin_rotation(&s.admin, &None);
    assert_eq!(res, Err(Ok(ExtError5::AdminRotationAlreadyEnabled.into())));
}
