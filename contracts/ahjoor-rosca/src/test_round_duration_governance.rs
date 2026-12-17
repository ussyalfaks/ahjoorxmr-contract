#![cfg(test)]
use super::*;
use crate::errors::ExtError;
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token, Address, Env, String, Vec,
};

struct Setup<'a> {
    env: Env,
    client: AhjoorContractClient<'a>,
    admin: Address,
    token: Address,
    members: Vec<Address>,
}

fn setup<'a>() -> Setup<'a> {
    let env = Env::default();
    env.mock_all_auths();

    let contract_id = env.register(AhjoorContract, ());
    let client = AhjoorContractClient::new(&env, &contract_id);

    let admin = Address::generate(&env);
    let token_contract = env.register_stellar_asset_contract_v2(admin.clone());
    let token = token_contract.address();
    let token_admin = token::StellarAssetClient::new(&env, &token);

    let mut members = Vec::new(&env);
    for _ in 0..2 {
        let member = Address::generate(&env);
        token_admin.mint(&member, &1_000);
        members.push_back(member);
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
            admin_commission_bps: 0,
        },
        &None,
    );

    client.set_round_duration_bounds(&admin, &3_600u64, &86_400u64);

    Setup {
        env,
        client,
        admin,
        token,
        members,
    }
}

fn active_round_duration(s: &Setup) -> u64 {
    s.env.as_contract(&s.client.address, || {
        s.env
            .storage()
            .instance()
            .get::<_, u64>(&DataKey::RoundDuration)
            .unwrap()
    })
}

fn approve_and_execute(s: &Setup, proposal_id: u32) {
    for member in s.members.iter() {
        s.client.vote_on_proposal(&member, &proposal_id, &true);
    }
    let timestamp = s.env.ledger().timestamp();
    s.env.ledger().set_timestamp(timestamp + 1);
    s.client.execute_proposal(&proposal_id);
}

fn create_change(s: &Setup, proposer: &Address, duration: Option<i128>) -> u32 {
    s.client.create_proposal(
        proposer,
        &ProposalType::ChangeRoundDuration,
        &String::from_str(&s.env, "change round duration"),
        proposer,
        &0,
        &duration,
    );
    s.client.get_proposal_counter() - 1
}

#[test]
fn test_change_round_duration_applies_from_next_round() {
    let s = setup();
    let proposer = s.members.get(0).unwrap();
    let before = active_round_duration(&s);

    let proposal_id = create_change(&s, &proposer, Some(7_200));
    approve_and_execute(&s, proposal_id);

    assert_eq!(
        s.client.get_proposal(&proposal_id).unwrap().status,
        ProposalStatus::Executed
    );
    // Scheduled, not applied to the current round.
    assert_eq!(s.client.get_pending_round_duration(), Some(7_200));
    assert_eq!(active_round_duration(&s), before);

    // Closing the current round starts the next one with the new duration.
    for member in s.members.iter() {
        s.client.contribute(&member, &s.token, &100);
    }
    assert_eq!(active_round_duration(&s), 7_200);
    assert_eq!(s.client.get_pending_round_duration(), None);
}

#[test]
fn test_change_round_duration_rejects_below_min() {
    let s = setup();
    let proposer = s.members.get(0).unwrap();

    let err = s
        .client
        .try_create_proposal(
            &proposer,
            &ProposalType::ChangeRoundDuration,
            &String::from_str(&s.env, "too short"),
            &proposer,
            &0,
            &Some(3_599),
        )
        .unwrap_err()
        .unwrap();
    assert_eq!(err, ExtError::RoundDurationOutOfBounds.into());
}

#[test]
fn test_change_round_duration_rejects_above_max() {
    let s = setup();
    let proposer = s.members.get(0).unwrap();

    let err = s
        .client
        .try_create_proposal(
            &proposer,
            &ProposalType::ChangeRoundDuration,
            &String::from_str(&s.env, "too long"),
            &proposer,
            &0,
            &Some(86_401),
        )
        .unwrap_err()
        .unwrap();
    assert_eq!(err, ExtError::RoundDurationOutOfBounds.into());
}

#[test]
fn test_change_round_duration_rejects_missing_or_negative_data() {
    let s = setup();
    let proposer = s.members.get(0).unwrap();

    for data in [None, Some(-1)] {
        let err = s
            .client
            .try_create_proposal(
                &proposer,
                &ProposalType::ChangeRoundDuration,
                &String::from_str(&s.env, "bad data"),
                &proposer,
                &0,
                &data,
            )
            .unwrap_err()
            .unwrap();
        assert_eq!(err, ExtError::RoundDurationOutOfBounds.into());
    }
}

#[test]
fn test_change_round_duration_revalidates_bounds_at_execution() {
    let s = setup();
    let proposer = s.members.get(0).unwrap();

    let proposal_id = create_change(&s, &proposer, Some(7_200));

    // Admin tightens the bounds after the proposal was created.
    s.client.set_round_duration_bounds(&s.admin, &3_600u64, &3_600u64);

    for member in s.members.iter() {
        s.client.vote_on_proposal(&member, &proposal_id, &true);
    }
    let timestamp = s.env.ledger().timestamp();
    s.env.ledger().set_timestamp(timestamp + 1);

    let err = s.client.try_execute_proposal(&proposal_id).unwrap_err().unwrap();
    assert_eq!(err, ExtError::RoundDurationOutOfBounds.into());
    assert_eq!(s.client.get_pending_round_duration(), None);
}

#[test]
fn test_change_round_duration_rejected_proposal_does_not_schedule() {
    let s = setup();
    let proposer = s.members.get(0).unwrap();
    let before = active_round_duration(&s);

    let proposal_id = create_change(&s, &proposer, Some(7_200));
    for member in s.members.iter() {
        s.client.vote_on_proposal(&member, &proposal_id, &false);
    }
    let timestamp = s.env.ledger().timestamp();
    s.env.ledger().set_timestamp(timestamp + 1);
    s.client.execute_proposal(&proposal_id);

    assert_eq!(
        s.client.get_proposal(&proposal_id).unwrap().status,
        ProposalStatus::Rejected
    );
    assert_eq!(s.client.get_pending_round_duration(), None);
    assert_eq!(active_round_duration(&s), before);
}
