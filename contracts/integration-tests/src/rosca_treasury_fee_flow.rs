use soroban_sdk::{
    testutils::{Address as _, Ledger, LedgerInfo},
    token, Address, Env, Vec,
};

use ahjoor_rosca::{AhjoorContract, AhjoorContractClient, PayoutStrategy, RoscaConfig, VotingMode};
use ahjoor_treasury::{TreasuryContract, TreasuryContractClient};

const CONTRIBUTION: i128 = 1_000;
const MEMBER_COUNT: u32 = 4;
const ROUND_DURATION: u64 = 86_400;
const FEE_BPS: u32 = 100; // 1%
const POT: i128 = CONTRIBUTION * MEMBER_COUNT as i128;
const FEE: i128 = POT * FEE_BPS as i128 / 10_000;

struct Harness<'a> {
    env: Env,
    admin: Address,
    rosca: AhjoorContractClient<'a>,
    token: token::Client<'a>,
    treasury: TreasuryContractClient<'a>,
    fee_recipient: Address,
    members: Vec<Address>,
}

/// Deploys a ROSCA group charging a 1% protocol fee to `fee_recipient`, plus
/// an `ahjoor-treasury` contract and a base token. Members are funded so the
/// round can complete purely through public `contribute()` calls.
fn setup<'a>() -> Harness<'a> {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set(LedgerInfo {
        timestamp: 1_000_000,
        protocol_version: 23,
        sequence_number: 100,
        network_id: Default::default(),
        base_reserve: 10,
        min_temp_entry_ttl: 16,
        min_persistent_entry_ttl: 16,
        max_entry_ttl: 6_312_000,
    });

    let admin = Address::generate(&env);
    let fee_recipient = Address::generate(&env);

    let token_admin = Address::generate(&env);
    let token_id = env.register_stellar_asset_contract_v2(token_admin.clone());
    let token = token::Client::new(&env, &token_id.address());
    let token_minter = token::StellarAssetClient::new(&env, &token_id.address());

    let treasury_id = env.register(TreasuryContract, ());
    let treasury = TreasuryContractClient::new(&env, &treasury_id);
    treasury.initialize(&admin);

    let rosca_id = env.register(AhjoorContract, ());
    let rosca = AhjoorContractClient::new(&env, &rosca_id);

    let mut members = Vec::new(&env);
    for _ in 0..MEMBER_COUNT {
        let m = Address::generate(&env);
        token_minter.mint(&m, &(CONTRIBUTION * 10));
        members.push_back(m);
    }

    let config = RoscaConfig {
        strategy: PayoutStrategy::RoundRobin,
        custom_order: None,
        penalty_amount: 0,
        exit_penalty_bps: 0,
        collective_goal: None,
        member_goals: None,
        fee_bps: FEE_BPS,
        fee_recipient: Some(fee_recipient.clone()),
        max_defaults: 3,
        grace_period_ledgers: 0,
        use_timestamp_schedule: false,
        round_duration_seconds: ROUND_DURATION,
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
    };

    rosca.init(
        &admin,
        &members,
        &CONTRIBUTION,
        &token_id.address(),
        &ROUND_DURATION,
        &config,
        &None,
    );

    Harness {
        env,
        admin,
        rosca,
        token,
        treasury,
        fee_recipient,
        members,
    }
}

/// Every member contributes once, which auto-completes round 0's payout.
fn complete_round(t: &Harness) {
    for m in t.members.iter() {
        t.rosca.contribute(&m, &t.token.address, &CONTRIBUTION);
    }
    let (round, _, _, _, _) = t.rosca.get_state();
    assert_eq!(round, 1, "round 0 should have paid out");
}

/// With a treasury set, the protocol fee on a payout lands in the
/// `ahjoor-treasury` contract instead of the configured `fee_recipient`.
#[test]
fn test_payout_fee_routes_to_treasury_when_set() {
    let t = setup();
    assert_eq!(t.rosca.get_treasury(), None);

    t.rosca.set_treasury(&t.admin, &Some(t.treasury.address.clone()));
    assert_eq!(t.rosca.get_treasury(), Some(t.treasury.address.clone()));

    complete_round(&t);

    assert_eq!(t.token.balance(&t.treasury.address), FEE);
    assert_eq!(t.token.balance(&t.fee_recipient), 0);
}

/// Without a treasury set, the payout fee still goes to `fee_recipient`.
#[test]
fn test_payout_fee_goes_to_fee_recipient_when_treasury_unset() {
    let t = setup();

    complete_round(&t);

    assert_eq!(t.token.balance(&t.fee_recipient), FEE);
    assert_eq!(t.token.balance(&t.treasury.address), 0);
}

/// Clearing the treasury restores routing to `fee_recipient`.
#[test]
fn test_clearing_treasury_restores_fee_recipient_routing() {
    let t = setup();
    t.rosca.set_treasury(&t.admin, &Some(t.treasury.address.clone()));
    t.rosca.set_treasury(&t.admin, &None);
    assert_eq!(t.rosca.get_treasury(), None);

    complete_round(&t);

    assert_eq!(t.token.balance(&t.fee_recipient), FEE);
    assert_eq!(t.token.balance(&t.treasury.address), 0);
}

/// Only the admin can set the treasury.
#[test]
fn test_set_treasury_requires_admin() {
    let t = setup();
    let stranger = Address::generate(&t.env);
    let r = t
        .rosca
        .try_set_treasury(&stranger, &Some(t.treasury.address.clone()));
    assert!(r.is_err());
    assert_eq!(t.rosca.get_treasury(), None);
}
