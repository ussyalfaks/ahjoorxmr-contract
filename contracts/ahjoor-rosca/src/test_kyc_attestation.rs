#![cfg(test)]
use super::*;
use crate::errors::ExtError4;
use soroban_sdk::{
    contract, contractimpl, contracttype,
    testutils::Address as _,
    token, Address, Env, Map, Vec,
};

// ── Mock KYC attestation issuer ──────────────────────────────────────────────

#[contracttype]
enum MockKey {
    Attested,
}

#[contract]
pub struct MockKycIssuer;

#[contractimpl]
impl MockKycIssuer {
    pub fn set_attested(env: Env, member: Address, attested: bool) {
        let mut map: Map<Address, bool> = env
            .storage()
            .instance()
            .get(&MockKey::Attested)
            .unwrap_or(Map::new(&env));
        map.set(member, attested);
        env.storage().instance().set(&MockKey::Attested, &map);
    }

    pub fn is_attested(env: Env, member: Address) -> bool {
        let map: Map<Address, bool> = env
            .storage()
            .instance()
            .get(&MockKey::Attested)
            .unwrap_or(Map::new(&env));
        map.get(member).unwrap_or(false)
    }
}

// ── Setup ────────────────────────────────────────────────────────────────────

struct Setup<'a> {
    env: Env,
    client: AhjoorContractClient<'a>,
    admin: Address,
    issuer: MockKycIssuerClient<'a>,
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

    let issuer_id = env.register(MockKycIssuer, ());
    let issuer = MockKycIssuerClient::new(&env, &issuer_id);

    Setup {
        env,
        client,
        admin,
        issuer,
    }
}

fn kyc_required() -> soroban_sdk::Error {
    ExtError4::KycAttestationRequired.into()
}

// ── Tests ────────────────────────────────────────────────────────────────────

#[test]
fn test_no_issuer_join_unchanged() {
    let s = setup();
    assert_eq!(s.client.get_kyc_issuer(), None);

    // Without an issuer, an unverified newcomer can be added by the admin.
    let newcomer = Address::generate(&s.env);
    s.client.add_member(&newcomer);
    assert!(s.client.get_payout_order().contains(&newcomer));
}

#[test]
fn test_admin_sets_and_clears_issuer() {
    let s = setup();
    s.client.set_kyc_issuer(&s.admin, &Some(s.issuer.address.clone()));
    assert_eq!(s.client.get_kyc_issuer(), Some(s.issuer.address.clone()));

    s.client.set_kyc_issuer(&s.admin, &None);
    assert_eq!(s.client.get_kyc_issuer(), None);
}

#[test]
fn test_add_member_requires_attestation() {
    let s = setup();
    s.client.set_kyc_issuer(&s.admin, &Some(s.issuer.address.clone()));

    let newcomer = Address::generate(&s.env);
    let res = s.client.try_add_member(&newcomer);
    assert_eq!(res.unwrap_err().unwrap(), kyc_required());

    s.issuer.set_attested(&newcomer, &true);
    s.client.add_member(&newcomer);
    assert!(s.client.get_payout_order().contains(&newcomer));
}

#[test]
fn test_join_with_invite_requires_attestation() {
    let s = setup();
    s.client.set_kyc_issuer(&s.admin, &Some(s.issuer.address.clone()));

    let invitee = Address::generate(&s.env);
    s.client.generate_invite(&invitee);
    let res = s.client.try_join_with_invite(&invitee);
    assert_eq!(res.unwrap_err().unwrap(), kyc_required());

    s.issuer.set_attested(&invitee, &true);
    s.client.join_with_invite(&invitee);
    assert!(s.client.get_payout_order().contains(&invitee));
}

#[test]
fn test_join_request_approval_requires_attestation() {
    let s = setup();
    s.client.set_kyc_issuer(&s.admin, &Some(s.issuer.address.clone()));
    s.client.set_group_private(&true);

    let requester = Address::generate(&s.env);
    s.client.request_to_join(&requester);
    let res = s.client.try_approve_join_request(&requester);
    assert_eq!(res.unwrap_err().unwrap(), kyc_required());
    assert!(!s.client.get_payout_order().contains(&requester));

    s.issuer.set_attested(&requester, &true);
    s.client.approve_join_request(&requester);
    assert!(s.client.get_payout_order().contains(&requester));
}

#[test]
fn test_attestation_revoked_blocks_join() {
    let s = setup();
    s.client.set_kyc_issuer(&s.admin, &Some(s.issuer.address.clone()));

    let invitee = Address::generate(&s.env);
    s.issuer.set_attested(&invitee, &true);
    s.issuer.set_attested(&invitee, &false);
    s.client.generate_invite(&invitee);
    assert!(s.client.try_join_with_invite(&invitee).is_err());
}
