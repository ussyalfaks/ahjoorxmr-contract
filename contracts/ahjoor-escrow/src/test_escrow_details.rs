#![cfg(test)]

use crate::{
    AhjoorEscrowContract, AhjoorEscrowContractClient, EscrowCreateRequest, EscrowStatus,
    Milestone, MilestoneStatus, ReleaseTranche,
};
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token::StellarAssetClient as TokenAdminClient,
    Address, BytesN, Env, String, Vec,
};

fn setup_test_env() -> (
    Env,
    Address,
    Address,
    Address,
    Address,
    AhjoorEscrowContractClient<'static>,
) {
    let env = Env::default();
    env.mock_all_auths();

    let admin = Address::generate(&env);
    let buyer = Address::generate(&env);
    let seller = Address::generate(&env);
    let arbiter = Address::generate(&env);

    let token_admin = Address::generate(&env);
    let token_addr = env
        .register_stellar_asset_contract_v2(token_admin.clone())
        .address();
    let token_admin_client = TokenAdminClient::new(&env, &token_addr);
    token_admin_client.mint(&buyer, &100_000);

    let contract_id = env.register(AhjoorEscrowContract, ());
    let client = AhjoorEscrowContractClient::new(&env, &contract_id);

    client.initialize(&admin);
    client.add_allowed_token(&admin, &token_addr);

    (env, buyer, seller, arbiter, token_addr, client)
}

fn make_request(
    env: &Env,
    seller: &Address,
    arbiter: &Address,
    token: &Address,
    amount: i128,
) -> EscrowCreateRequest {
    EscrowCreateRequest {
        seller: seller.clone(),
        arbiter: arbiter.clone(),
        amount,
        token: token.clone(),
        deadline: env.ledger().timestamp() + 86400,
        metadata_hash: None,
        sellers: Vec::new(env),
        auto_renew: false,
        renewal_count: 0,
        buyer_inactivity_secs: 0,
        min_lock_until: None,
        release_base: None,
        release_quote: None,
        release_comparison: None,
        release_threshold_price: None,
        arbiter_fee_bps: None,
        dispute_default_winner: None,
        auto_renew_max_renewals: None,
        auto_renew_interval_ledgers: None,
    }
}

#[test]
fn test_escrow_details_omits_absent_features() {
    let (env, buyer, seller, arbiter, token, client) = setup_test_env();
    let req = make_request(&env, &seller, &arbiter, &token, 1000);
    let escrow_id = client.create_escrow(&buyer, &req);

    let details = client.get_escrow_details(&escrow_id);

    assert_eq!(details.escrow, client.get_escrow(&escrow_id));
    assert_eq!(
        details.status_history,
        client.get_escrow_status_history(&escrow_id)
    );
    assert_eq!(details.dispute, None);
    assert_eq!(details.milestones, None);
    assert_eq!(details.inspector_report, None);
    assert_eq!(details.release_schedule, None);
    assert_eq!(details.settlement_offer, None);
}

#[test]
fn test_escrow_details_matches_inspector_report() {
    let (env, buyer, seller, arbiter, token, client) = setup_test_env();
    let inspector = Address::generate(&env);
    let req = make_request(&env, &seller, &arbiter, &token, 1000);
    let escrow_id = client.create_escrow_with_inspector(&buyer, &req, &Some(inspector.clone()));

    client.seller_mark_complete(&seller, &escrow_id);
    let report_hash = BytesN::<32>::from_array(&env, &[7u8; 32]);
    client.submit_inspection_result(&inspector, &escrow_id, &true, &report_hash);

    let details = client.get_escrow_details(&escrow_id);
    assert_eq!(details.escrow.status, EscrowStatus::InspectionPassed);
    assert_eq!(
        details.inspector_report,
        client.get_inspector_report(&escrow_id)
    );
    assert!(details.inspector_report.is_some());
}

#[test]
fn test_escrow_details_matches_dispute_and_settlement() {
    let (env, buyer, seller, arbiter, token, client) = setup_test_env();
    let req = make_request(&env, &seller, &arbiter, &token, 1000);
    let escrow_id = client.create_escrow(&buyer, &req);

    client.dispute_escrow(&buyer, &escrow_id, &String::from_str(&env, "not delivered"), &1000);
    client.propose_settlement(&buyer, &escrow_id, &400);

    let details = client.get_escrow_details(&escrow_id);
    assert_eq!(details.dispute, Some(client.get_dispute(&escrow_id)));
    assert_eq!(
        details.settlement_offer,
        client.get_settlement_offer(&escrow_id)
    );
    assert!(details.settlement_offer.is_some());
    assert_eq!(
        details.status_history,
        client.get_escrow_status_history(&escrow_id)
    );
}

#[test]
fn test_escrow_details_matches_milestones() {
    let (env, buyer, seller, arbiter, token, client) = setup_test_env();
    let mut milestones = Vec::new(&env);
    milestones.push_back(Milestone {
        description_hash: BytesN::<32>::from_array(&env, &[1u8; 32]),
        amount: 600,
        status: MilestoneStatus::Pending,
    });
    milestones.push_back(Milestone {
        description_hash: BytesN::<32>::from_array(&env, &[2u8; 32]),
        amount: 400,
        status: MilestoneStatus::Pending,
    });
    let deadline = env.ledger().timestamp() + 86400;
    let escrow_id =
        client.create_milestone_escrow(&buyer, &seller, &arbiter, &token, &deadline, &milestones);

    let details = client.get_escrow_details(&escrow_id);
    assert_eq!(details.milestones, Some(client.get_milestones(&escrow_id)));
    assert!(details.milestones.is_some());
}

#[test]
fn test_escrow_details_matches_release_schedule() {
    let (env, buyer, seller, arbiter, token, client) = setup_test_env();
    let now = env.ledger().timestamp();
    let mut schedule = Vec::new(&env);
    schedule.push_back(ReleaseTranche {
        unlock_at: now + 100,
        amount: 500,
        claimed: false,
    });
    schedule.push_back(ReleaseTranche {
        unlock_at: now + 200,
        amount: 500,
        claimed: false,
    });
    let escrow_id = client.create_escrow_with_schedule(
        &buyer,
        &seller,
        &arbiter,
        &token,
        &(now + 86400),
        &schedule,
    );

    let details = client.get_escrow_details(&escrow_id);
    assert_eq!(
        details.release_schedule,
        Some(client.get_release_schedule(&escrow_id))
    );
    assert!(details.release_schedule.is_some());
}
