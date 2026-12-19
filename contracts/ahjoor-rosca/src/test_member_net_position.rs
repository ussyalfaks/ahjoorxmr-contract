#![cfg(test)]
use super::*;
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token, Address, Env, Vec,
};

const CONTRIBUTION: i128 = 100;
const PENALTY: i128 = 50;
const START_BALANCE: i128 = 1_000;
const POT: i128 = CONTRIBUTION * 3;

struct Setup<'a> {
    env: Env,
    contract_id: Address,
    client: AhjoorContractClient<'a>,
    admin: Address,
    token: Address,
    members: Vec<Address>,
}

fn config() -> RoscaConfig {
    RoscaConfig {
        strategy: PayoutStrategy::RoundRobin,
        custom_order: None,
        penalty_amount: PENALTY,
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
    }
}

/// A three-member group. When `reserve_balance > 0` the emergency reserve is
/// enabled and funded so members can borrow from it.
fn setup<'a>(reserve_balance: i128) -> Setup<'a> {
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
    for _ in 0..3 {
        let m = Address::generate(&env);
        token_admin.mint(&m, &START_BALANCE);
        members.push_back(m);
    }
    // Admin acts as the reward depositor in the bonus test.
    token_admin.mint(&admin, &START_BALANCE);

    client.init(&admin, &members, &CONTRIBUTION, &token, &3_600, &config(), &None);

    if reserve_balance > 0 {
        token_admin.mint(&contract_id, &reserve_balance);
        env.as_contract(&contract_id, || {
            env.storage()
                .instance()
                .set(&DataKey3::ReserveEnabled, &true);
            env.storage()
                .persistent()
                .set(&DataKey3::EmergencyReserveBalance, &reserve_balance);
        });
    }

    Setup {
        env,
        contract_id,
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

    /// Change in a member's token balance since setup.
    fn delta(&self, i: u32) -> i128 {
        self.balance(&self.member(i)) - START_BALANCE
    }

    fn set_time(&self, ts: u64) {
        self.env.ledger().set_timestamp(ts);
    }

    fn full_round(&self) {
        for m in self.members.iter() {
            self.client.contribute(&m, &self.token, &CONTRIBUTION);
        }
    }

    fn position(&self, i: u32) -> MemberNetPosition {
        self.client.get_member_net_position(&self.member(i))
    }
}

#[test]
fn test_fresh_member_has_zero_position() {
    let s = setup(0);
    assert_eq!(
        s.position(0),
        MemberNetPosition {
            contributed: 0,
            received: 0,
            penalties: 0,
            bonuses: 0,
            outstanding_loans: 0,
            net: 0,
        }
    );
}

#[test]
fn test_payout_and_contributions_reconcile_with_token_transfers() {
    let s = setup(0);
    // Round 0 is paid to member 0, who therefore receives the whole pot.
    s.full_round();

    let p0 = s.position(0);
    assert_eq!(p0.contributed, CONTRIBUTION);
    assert_eq!(p0.received, POT);
    assert_eq!(p0.net, POT - CONTRIBUTION);
    assert_eq!(s.delta(0), p0.net + p0.outstanding_loans);

    for i in 1..3 {
        let p = s.position(i);
        assert_eq!(p.contributed, CONTRIBUTION);
        assert_eq!(p.received, 0);
        assert_eq!(p.net, -CONTRIBUTION);
        assert_eq!(s.delta(i), p.net + p.outstanding_loans);
    }
}

#[test]
fn test_penalty_reduces_net_and_reconciles_with_token_transfers() {
    let s = setup(0);
    // Round 0: everyone pays, member 0 receives the pot.
    s.full_round();

    // Round 1: members 0 and 1 pay, member 2 defaults.
    s.client.contribute(&s.member(0), &s.token, &CONTRIBUTION);
    s.client.contribute(&s.member(1), &s.token, &CONTRIBUTION);
    let deadline = s.client.get_group_info().round_deadline;
    s.set_time(deadline + 1);
    s.client.close_round();
    s.client.penalise_defaulter(&s.member(2));

    let p2 = s.position(2);
    assert_eq!(p2.contributed, CONTRIBUTION);
    assert_eq!(p2.penalties, PENALTY);
    assert_eq!(p2.received, 0);
    assert_eq!(p2.net, -(CONTRIBUTION + PENALTY));
    assert_eq!(s.delta(2), p2.net + p2.outstanding_loans);

    // Member 1 paid in both rounds and was never charged a penalty.
    let p1 = s.position(1);
    assert_eq!(p1.contributed, 2 * CONTRIBUTION);
    assert_eq!(p1.penalties, 0);
    assert_eq!(s.delta(1), p1.net + p1.outstanding_loans);
}

#[test]
fn test_loan_principal_is_outstanding_until_repaid() {
    let s = setup(1_000);
    let borrower = s.member(0);

    let loan_id = s.client.request_emergency_loan(&borrower, &100, &1_000);
    let p = s.position(0);
    assert_eq!(p.outstanding_loans, 100);
    assert_eq!(p.net, 0);
    assert_eq!(s.delta(0), p.net + p.outstanding_loans);

    s.client.repay_emergency_loan(&borrower, &loan_id, &40);
    let p = s.position(0);
    assert_eq!(p.outstanding_loans, 60);
    assert_eq!(p.net, 0);
    assert_eq!(s.delta(0), 60);
    assert_eq!(s.delta(0), p.net + p.outstanding_loans);

    s.client.repay_emergency_loan(&borrower, &loan_id, &60);
    let p = s.position(0);
    assert_eq!(p.outstanding_loans, 0);
    assert_eq!(s.delta(0), 0);
    assert_eq!(s.delta(0), p.net + p.outstanding_loans);
}

#[test]
fn test_claimed_rewards_count_as_bonuses() {
    let s = setup(0);
    s.full_round();

    s.client.deposit_rewards(&s.admin, &300);
    let m = s.member(1);
    let claimable = s.client.get_claimable_reward(&m);
    assert!(claimable > 0);
    s.client.claim_rewards(&m);

    let p = s.position(1);
    assert_eq!(p.bonuses, claimable);
    assert_eq!(p.net, claimable - CONTRIBUTION);
    assert_eq!(s.delta(1), p.net + p.outstanding_loans);
}
