#![cfg(test)]
use super::*;
use crate::admin_commission::MAX_ADMIN_COMMISSION_BPS;
use crate::errors::ExtError4;
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token, Address, Env, String, Vec,
};

const CONTRIBUTION: i128 = 100;
const MEMBERS: u32 = 3;
const POT: i128 = MEMBERS as i128 * CONTRIBUTION;
const ROUND_SECONDS: u64 = 3_600;
const START_BALANCE: i128 = 1_000;

struct Setup<'a> {
    env: Env,
    client: AhjoorContractClient<'a>,
    admin: Address,
    token: Address,
    members: Vec<Address>,
}

fn config(admin_commission_bps: u32) -> RoscaConfig {
    RoscaConfig {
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
        admin_commission_bps,
    }
}

/// Registers the contract and returns the pieces needed to init it, without
/// calling `init`.
fn fresh<'a>() -> (Env, AhjoorContractClient<'a>, Address, Address, Vec<Address>) {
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
    for _ in 0..MEMBERS {
        let m = Address::generate(&env);
        token_admin.mint(&m, &START_BALANCE);
        members.push_back(m);
    }
    (env, client, admin, token, members)
}

fn setup<'a>(admin_commission_bps: u32) -> Setup<'a> {
    let (env, client, admin, token, members) = fresh();
    client.init(
        &admin,
        &members,
        &CONTRIBUTION,
        &token,
        &ROUND_SECONDS,
        &config(admin_commission_bps),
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

impl<'a> Setup<'a> {
    fn member(&self, i: u32) -> Address {
        self.members.get(i).unwrap()
    }

    fn balance(&self, who: &Address) -> i128 {
        token::Client::new(&self.env, &self.token).balance(who)
    }

    /// Every member pays, which closes and pays out the round.
    fn full_round(&self) {
        for i in 0..MEMBERS {
            self.client
                .contribute(&self.member(i), &self.token, &CONTRIBUTION);
        }
    }

    fn approve_and_execute(&self, proposal_id: u32) {
        for member in self.members.iter() {
            self.client.vote_on_proposal(&member, &proposal_id, &true);
        }
        let timestamp = self.env.ledger().timestamp();
        self.env.ledger().set_timestamp(timestamp + 1);
        self.client.execute_proposal(&proposal_id);
    }

    fn create_commission_change(&self, proposer: &Address, bps: Option<i128>) -> u32 {
        self.client.create_proposal(
            proposer,
            &ProposalType::ChangeAdminCommission,
            &String::from_str(&self.env, "change admin commission"),
            proposer,
            &0,
            &bps,
        );
        self.client.get_proposal_counter() - 1
    }
}

#[test]
fn test_commission_is_deducted_from_payout_and_paid_to_admin() {
    let s = setup(500); // 5%
    assert_eq!(s.client.get_admin_commission_bps(), 500);

    s.full_round();

    let commission = POT * 500 / 10_000; // 15
    assert_eq!(s.balance(&s.admin), commission);
    // Round 0 pays the first member the pot minus the commission.
    assert_eq!(
        s.balance(&s.member(0)),
        START_BALANCE - CONTRIBUTION + POT - commission
    );
}

#[test]
fn test_zero_commission_pays_full_payout() {
    let s = setup(0);
    assert_eq!(s.client.get_admin_commission_bps(), 0);

    s.full_round();

    assert_eq!(s.balance(&s.admin), 0);
    assert_eq!(s.balance(&s.member(0)), START_BALANCE - CONTRIBUTION + POT);
}

#[test]
fn test_init_rejects_commission_above_protocol_max() {
    let (_env, client, admin, token, members) = fresh();
    assert_eq!(MAX_ADMIN_COMMISSION_BPS, 500);

    let err = client
        .try_init(
            &admin,
            &members,
            &CONTRIBUTION,
            &token,
            &ROUND_SECONDS,
            &config(MAX_ADMIN_COMMISSION_BPS + 1),
            &None,
        )
        .unwrap_err()
        .unwrap();
    assert_eq!(err, ExtError4::AdminCommissionExceedsMaximum.into());
}

#[test]
fn test_governance_proposal_changes_commission_for_later_payouts() {
    let s = setup(0);
    let proposer = s.member(0);

    let proposal_id = s.create_commission_change(&proposer, Some(200));
    s.approve_and_execute(proposal_id);

    assert_eq!(
        s.client.get_proposal(&proposal_id).unwrap().status,
        ProposalStatus::Executed
    );
    assert_eq!(s.client.get_admin_commission_bps(), 200);

    s.full_round();

    let commission = POT * 200 / 10_000; // 6
    assert_eq!(s.balance(&s.admin), commission);
    assert_eq!(
        s.balance(&s.member(0)),
        START_BALANCE - CONTRIBUTION + POT - commission
    );
}

#[test]
fn test_rejected_proposal_leaves_commission_unchanged() {
    let s = setup(300);
    let proposer = s.member(0);

    let proposal_id = s.create_commission_change(&proposer, Some(100));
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
    assert_eq!(s.client.get_admin_commission_bps(), 300);
}

#[test]
fn test_proposal_rejects_commission_above_protocol_max() {
    let s = setup(0);
    let proposer = s.member(0);

    let err = s
        .client
        .try_create_proposal(
            &proposer,
            &ProposalType::ChangeAdminCommission,
            &String::from_str(&s.env, "too high"),
            &proposer,
            &0,
            &Some((MAX_ADMIN_COMMISSION_BPS + 1) as i128),
        )
        .unwrap_err()
        .unwrap();
    assert_eq!(err, ExtError4::AdminCommissionExceedsMaximum.into());
}

#[test]
fn test_proposal_rejects_missing_or_negative_commission() {
    let s = setup(0);
    let proposer = s.member(0);

    for data in [None, Some(-1)] {
        let err = s
            .client
            .try_create_proposal(
                &proposer,
                &ProposalType::ChangeAdminCommission,
                &String::from_str(&s.env, "bad data"),
                &proposer,
                &0,
                &data,
            )
            .unwrap_err()
            .unwrap();
        assert_eq!(err, ExtError4::InvalidAdminCommission.into());
    }
}
