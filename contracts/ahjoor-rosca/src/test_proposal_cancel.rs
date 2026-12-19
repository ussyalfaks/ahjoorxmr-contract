#![cfg(test)]
//! #1290: proposal creators (or the admin) can cancel an open proposal.
use super::*;
use crate::errors::{Error, ExtError5};
use soroban_sdk::{
    testutils::{Address as _, Events, Ledger},
    token, Address, BytesN, Env, IntoVal, String, Symbol, Val, Vec,
};

const VOTING: u64 = 1_000;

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
    env.ledger().with_mut(|l| l.timestamp = 10_000);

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
    s.client.create_proposal(
        creator,
        &ProposalType::RuleChange,
        &String::from_str(&s.env, "raise penalty"),
        creator,
        &VOTING,
        &Some(10),
    );
    s.client.get_proposal_counter() - 1
}

fn advance(s: &Setup, secs: u64) {
    let t = s.env.ledger().timestamp();
    s.env.ledger().set_timestamp(t + secs);
}

fn status(s: &Setup, id: u32) -> ProposalStatus {
    s.client.get_proposal(&id).unwrap().status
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

// ── Who can cancel ───────────────────────────────────────────────────────────

#[test]
fn creator_cancels_proposal_without_votes() {
    let s = setup(3);
    let m = s.members.get(1).unwrap();
    let id = propose(&s, &m);
    s.client.cancel_proposal(&m, &id);
    assert_eq!(status(&s, id), ProposalStatus::Cancelled);
}

#[test]
fn admin_cancels_another_members_proposal() {
    let s = setup(3);
    let m = s.members.get(1).unwrap();
    let id = propose(&s, &m);
    s.client.cancel_proposal(&s.admin, &id);
    assert_eq!(status(&s, id), ProposalStatus::Cancelled);
}

#[test]
fn other_members_cannot_cancel() {
    let s = setup(3);
    let creator = s.members.get(1).unwrap();
    let other = s.members.get(2).unwrap();
    let id = propose(&s, &creator);
    let res = s.client.try_cancel_proposal(&other, &id);
    assert_eq!(res, Err(Ok(ExtError5::NotProposalCreatorOrAdmin.into())));
    assert_eq!(status(&s, id), ProposalStatus::Pending);
}

#[test]
fn cancel_emits_event() {
    let s = setup(3);
    let m = s.members.get(1).unwrap();
    let id = propose(&s, &m);
    s.client.cancel_proposal(&m, &id);
    let expected: Vec<Val> = (Symbol::new(&s.env, "proposal_cancelled"), id).into_val(&s.env);
    assert!(s.env.events().all().iter().any(|e| e.1 == expected));
}

#[test]
fn unknown_proposal_cannot_be_cancelled() {
    let s = setup(3);
    let res = s.client.try_cancel_proposal(&s.admin, &42);
    assert_eq!(res, Err(Ok(Error::ProposalNotFound.into())));
}

// ── Votes and the cutoff ─────────────────────────────────────────────────────

#[test]
fn proposal_with_votes_cannot_be_cancelled_by_default() {
    let s = setup(3);
    let m = s.members.get(1).unwrap();
    let id = propose(&s, &m);
    s.client
        .vote_on_proposal(&s.members.get(2).unwrap(), &id, &false);
    assert_eq!(s.client.get_proposal_cancel_cutoff(), 0);
    let res = s.client.try_cancel_proposal(&m, &id);
    assert_eq!(res, Err(Ok(ExtError5::ProposalCancelWindowClosed.into())));
    // The admin is held to the same rule.
    let res = s.client.try_cancel_proposal(&s.admin, &id);
    assert_eq!(res, Err(Ok(ExtError5::ProposalCancelWindowClosed.into())));
}

#[test]
fn proposal_with_votes_can_be_cancelled_before_cutoff() {
    let s = setup(3);
    s.client.set_proposal_cancel_cutoff(&s.admin, &300);
    assert_eq!(s.client.get_proposal_cancel_cutoff(), 300);
    let m = s.members.get(1).unwrap();
    let id = propose(&s, &m);
    s.client
        .vote_on_proposal(&s.members.get(2).unwrap(), &id, &true);
    advance(&s, 299);
    s.client.cancel_proposal(&m, &id);
    assert_eq!(status(&s, id), ProposalStatus::Cancelled);
}

#[test]
fn proposal_with_votes_cannot_be_cancelled_at_or_after_cutoff() {
    let s = setup(3);
    s.client.set_proposal_cancel_cutoff(&s.admin, &300);
    let m = s.members.get(1).unwrap();
    let id = propose(&s, &m);
    s.client
        .vote_on_proposal(&s.members.get(2).unwrap(), &id, &true);
    advance(&s, 300);
    let res = s.client.try_cancel_proposal(&m, &id);
    assert_eq!(res, Err(Ok(ExtError5::ProposalCancelWindowClosed.into())));
}

#[test]
fn proposal_without_votes_can_be_cancelled_after_cutoff() {
    let s = setup(3);
    s.client.set_proposal_cancel_cutoff(&s.admin, &300);
    let m = s.members.get(1).unwrap();
    let id = propose(&s, &m);
    advance(&s, 900);
    s.client.cancel_proposal(&m, &id);
    assert_eq!(status(&s, id), ProposalStatus::Cancelled);
}

#[test]
fn set_cancel_cutoff_requires_admin() {
    let s = setup(3);
    let m = s.members.get(1).unwrap();
    assert!(s.client.try_set_proposal_cancel_cutoff(&m, &300).is_err());
}

#[test]
fn cannot_cancel_after_voting_window_ends() {
    let s = setup(3);
    let m = s.members.get(1).unwrap();
    let id = propose(&s, &m);
    advance(&s, VOTING + 1);
    let res = s.client.try_cancel_proposal(&m, &id);
    assert_eq!(res, Err(Ok(Error::VotingDeadlinePassed.into())));
}

// ── Cancelled proposals are closed ───────────────────────────────────────────

#[test]
fn cancelled_proposal_cannot_be_executed() {
    let s = setup(3);
    let m = s.members.get(1).unwrap();
    let id = propose(&s, &m);
    s.client.cancel_proposal(&m, &id);
    advance(&s, VOTING + 1);
    let res = s.client.try_execute_proposal(&id);
    assert_eq!(res, Err(Ok(Error::ProposalNotPending.into())));
    assert_eq!(status(&s, id), ProposalStatus::Cancelled);
}

#[test]
fn cancelled_proposal_cannot_be_voted_on() {
    let s = setup(3);
    let m = s.members.get(1).unwrap();
    let id = propose(&s, &m);
    s.client.cancel_proposal(&m, &id);
    let res = s
        .client
        .try_vote_on_proposal(&s.members.get(2).unwrap(), &id, &true);
    assert_eq!(res, Err(Ok(Error::ProposalNotPending.into())));
}

#[test]
fn cancelled_proposal_cannot_be_cancelled_again() {
    let s = setup(3);
    let m = s.members.get(1).unwrap();
    let id = propose(&s, &m);
    s.client.cancel_proposal(&m, &id);
    let res = s.client.try_cancel_proposal(&m, &id);
    assert_eq!(res, Err(Ok(Error::ProposalNotPending.into())));
}

#[test]
fn settled_proposal_cannot_be_cancelled() {
    let s = setup(3);
    let m = s.members.get(1).unwrap();
    let id = propose(&s, &m);
    for v in s.members.iter() {
        s.client.vote_on_proposal(&v, &id, &true);
    }
    advance(&s, VOTING + 1);
    s.client.execute_proposal(&id);
    let res = s.client.try_cancel_proposal(&m, &id);
    assert_eq!(res, Err(Ok(Error::ProposalNotPending.into())));
    assert_eq!(status(&s, id), ProposalStatus::Executed);
}

#[test]
fn cancelled_proposal_is_marked_in_views() {
    let s = setup(3);
    let m = s.members.get(1).unwrap();
    let keep = propose(&s, &m);
    let drop = propose(&s, &m);
    s.client.cancel_proposal(&m, &drop);
    let p = s.client.get_proposal(&drop).unwrap();
    assert_eq!(p.status, ProposalStatus::Cancelled);
    assert_eq!(p.creator, m);
    // Other proposals are untouched.
    assert_eq!(status(&s, keep), ProposalStatus::Pending);
}

// ── Interaction with spam controls ───────────────────────────────────────────

#[test]
fn cancel_frees_open_proposal_slot() {
    let s = setup(3);
    let m = s.members.get(1).unwrap();
    s.client.set_max_open_proposals(&s.admin, &1);
    let id = propose(&s, &m);
    assert_eq!(s.client.get_open_proposal_count(&m), 1);
    s.client.cancel_proposal(&m, &id);
    assert_eq!(s.client.get_open_proposal_count(&m), 0);
    propose(&s, &m);
}

#[test]
fn creator_cancel_refunds_deposit() {
    let s = setup(3);
    let m = s.members.get(1).unwrap();
    s.client.set_proposal_deposit(&s.admin, &50);
    let id = propose(&s, &m);
    assert_eq!(balance(&s, &m), 10_000 - 50);
    s.client.cancel_proposal(&m, &id);
    assert_eq!(balance(&s, &m), 10_000);
    assert_eq!(s.client.get_proposal_deposit(&id), None);
    assert_eq!(reward_pool(&s), 0);
}

#[test]
fn admin_cancel_forfeits_deposit_to_reward_pool() {
    let s = setup(3);
    let m = s.members.get(1).unwrap();
    s.client.set_proposal_deposit(&s.admin, &50);
    let id = propose(&s, &m);
    s.client.cancel_proposal(&s.admin, &id);
    assert_eq!(balance(&s, &m), 10_000 - 50);
    assert_eq!(s.client.get_proposal_deposit(&id), None);
    assert_eq!(reward_pool(&s), 50);
}

#[test]
fn cancelled_freeze_proposal_drops_its_reason() {
    let s = setup(3);
    let m = s.members.get(1).unwrap();
    s.client
        .propose_member_freeze(&m, &BytesN::from_array(&s.env, &[9u8; 32]));
    let id = s.client.get_proposal_counter() - 1;
    s.client.cancel_proposal(&m, &id);
    let still_stored = s.env.as_contract(&s.client.address, || {
        let reasons: Map<u32, BytesN<32>> = s
            .env
            .storage()
            .instance()
            .get(&DataKey3::MemberFreezeReasons)
            .unwrap_or(Map::new(&s.env));
        reasons.contains_key(id)
    });
    assert!(!still_stored);
    assert_eq!(status(&s, id), ProposalStatus::Cancelled);
}
