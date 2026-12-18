#![cfg(test)]
use super::*;
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token::StellarAssetClient as TokenAdminClient,
    Address, Env, String, Vec,
};

struct Setup<'a> {
    env: Env,
    client: AhjoorEscrowContractClient<'a>,
    admin: Address,
    buyer: Address,
    seller: Address,
    arbiter: Address,
    token_addr: Address,
}

fn setup<'a>() -> Setup<'a> {
    let env = Env::default();
    env.mock_all_auths();

    let contract_id = env.register(AhjoorEscrowContract, ());
    let client = AhjoorEscrowContractClient::new(&env, &contract_id);

    let admin = Address::generate(&env);
    let buyer = Address::generate(&env);
    let seller = Address::generate(&env);
    let arbiter = Address::generate(&env);

    let token_addr = env
        .register_stellar_asset_contract_v2(admin.clone())
        .address();
    TokenAdminClient::new(&env, &token_addr).mint(&buyer, &10_000);

    client.initialize(&admin);
    client.add_allowed_token(&admin, &token_addr);

    env.ledger().with_mut(|li| li.timestamp = 1_000);

    Setup {
        env,
        client,
        admin,
        buyer,
        seller,
        arbiter,
        token_addr,
    }
}

fn set_time(s: &Setup, t: u64) {
    s.env.ledger().with_mut(|li| li.timestamp = t);
}

/// Escrow created at t=1_000 with deadline t=11_000.
fn make_escrow(s: &Setup) -> u32 {
    s.client.create_escrow(
        &s.buyer,
        &s.seller,
        &s.arbiter,
        &500,
        &s.token_addr,
        &11_000,
        &None,
        &Vec::new(&s.env),
        &false,
        &0u32,
    )
}

#[test]
fn test_default_max_hold_is_thirty_days() {
    let s = setup();
    assert_eq!(s.client.get_max_force_majeure_hold(), 30 * 24 * 60 * 60);
}

#[test]
fn test_admin_sets_max_hold() {
    let s = setup();
    s.client.set_max_force_majeure_hold(&s.admin, &5_000);
    assert_eq!(s.client.get_max_force_majeure_hold(), 5_000);
}

#[test]
fn test_zero_max_hold_rejected() {
    let s = setup();
    assert!(s
        .client
        .try_set_max_force_majeure_hold(&s.admin, &0)
        .is_err());
}

#[test]
fn test_ending_hold_extends_deadline_by_hold_duration() {
    let s = setup();
    let escrow_id = make_escrow(&s);

    set_time(&s, 2_000);
    s.client.place_force_majeure_hold(&s.buyer, &s.seller, &escrow_id);

    set_time(&s, 5_000);
    s.client.end_force_majeure_hold(&s.buyer, &escrow_id);

    // Held for 3 000 s, so the 11 000 deadline moves to 14 000.
    assert_eq!(s.client.get_escrow(&escrow_id).deadline, 14_000);
}

#[test]
fn test_auto_release_does_not_advance_during_hold() {
    let s = setup();
    let escrow_id = make_escrow(&s);

    set_time(&s, 2_000);
    s.client.place_force_majeure_hold(&s.buyer, &s.seller, &escrow_id);

    // Well past the original deadline, but the clock is frozen.
    set_time(&s, 50_000);
    assert!(s
        .client
        .try_auto_release_expired(&escrow_id, &s.seller)
        .is_err());

    // Ending the hold at 50 000 extends the deadline to 11 000 + 48 000 = 59 000.
    s.client.end_force_majeure_hold(&s.buyer, &escrow_id);
    set_time(&s, 58_000);
    assert!(s
        .client
        .try_auto_release_expired(&escrow_id, &s.seller)
        .is_err());

    set_time(&s, 60_000);
    s.client.auto_release_expired(&escrow_id, &s.seller);
    assert_eq!(
        s.client.get_escrow(&escrow_id).status,
        EscrowStatus::Refunded
    );
}

#[test]
fn test_inactivity_clock_does_not_advance_during_hold() {
    let s = setup();
    let escrow_id = s.client.create_escrow_with_inactivity(
        &s.buyer,
        &s.seller,
        &s.arbiter,
        &500,
        &s.token_addr,
        &1_000_000,
        &None,
        &Vec::new(&s.env),
        &0u32,
        &1_000,
    );

    // Last buyer action at creation (t=1 000); hold from t=1 500 (500 s idle).
    set_time(&s, 1_500);
    s.client.place_force_majeure_hold(&s.buyer, &s.seller, &escrow_id);

    set_time(&s, 10_000);
    assert!(s
        .client
        .try_claim_inactivity_release(&s.seller, &escrow_id)
        .is_err());

    // Hold ends at 10 000 (8 500 s held): last action shifts to 9 500.
    s.client.end_force_majeure_hold(&s.buyer, &escrow_id);
    set_time(&s, 10_400);
    assert!(s
        .client
        .try_claim_inactivity_release(&s.seller, &escrow_id)
        .is_err());

    set_time(&s, 10_500);
    s.client.claim_inactivity_release(&s.seller, &escrow_id);
    assert_eq!(
        s.client.get_escrow(&escrow_id).status,
        EscrowStatus::Released
    );
}

#[test]
fn test_hold_is_capped_by_admin_max() {
    let s = setup();
    s.client.set_max_force_majeure_hold(&s.admin, &1_000);
    let escrow_id = make_escrow(&s);

    set_time(&s, 2_000);
    s.client.place_force_majeure_hold(&s.buyer, &s.seller, &escrow_id);

    // Cap is 1 000 s, so the clock stops freezing at t=3 000 and the escrow
    // expires again without anyone ending the hold.
    set_time(&s, 50_000);
    s.client.auto_release_expired(&escrow_id, &s.seller);
    assert_eq!(
        s.client.get_escrow(&escrow_id).status,
        EscrowStatus::Refunded
    );
}

#[test]
fn test_capped_hold_extends_deadline_by_capped_duration_only() {
    let s = setup();
    s.client.set_max_force_majeure_hold(&s.admin, &1_000);
    let escrow_id = make_escrow(&s);

    set_time(&s, 2_000);
    s.client.place_force_majeure_hold(&s.buyer, &s.seller, &escrow_id);

    set_time(&s, 50_000);
    s.client.end_force_majeure_hold(&s.buyer, &escrow_id);

    assert_eq!(s.client.get_escrow(&escrow_id).deadline, 12_000);
}

#[test]
fn test_dispute_timeout_does_not_advance_during_hold() {
    let s = setup();
    let escrow_id = make_escrow(&s);

    // Dispute raised at t=1 000; default timeout is 7 days.
    s.client.dispute_escrow(
        &s.buyer,
        &escrow_id,
        &String::from_str(&s.env, "delivery blocked"),
        &500,
    );

    set_time(&s, 2_000);
    s.client.place_force_majeure_hold(&s.buyer, &s.seller, &escrow_id);

    let timeout = 7 * 24 * 60 * 60;
    set_time(&s, 1_000 + timeout + 5_000);
    assert!(s.client.try_enforce_dispute_timeout(&escrow_id).is_err());

    // Hold ends with dispute clock shifted from 1 000 to ts - 1 000, so the
    // dispute has only 1 000 s of elapsed time under the frozen clock.
    s.client.end_force_majeure_hold(&s.buyer, &escrow_id);
    assert!(s.client.try_enforce_dispute_timeout(&escrow_id).is_err());

    set_time(&s, 1_000 + 2 * timeout + 5_000);
    s.client.enforce_dispute_timeout(&escrow_id);
    assert_eq!(
        s.client.get_escrow(&escrow_id).status,
        EscrowStatus::Refunded
    );
}

#[test]
fn test_extend_deadline_blocked_while_on_hold() {
    let s = setup();
    let escrow_id = make_escrow(&s);

    set_time(&s, 2_000);
    s.client.place_force_majeure_hold(&s.buyer, &s.seller, &escrow_id);

    assert!(s
        .client
        .try_extend_deadline(&s.buyer, &escrow_id, &20_000)
        .is_err());
}

#[test]
fn test_cannot_place_hold_twice() {
    let s = setup();
    let escrow_id = make_escrow(&s);

    s.client.place_force_majeure_hold(&s.buyer, &s.seller, &escrow_id);
    assert!(s
        .client
        .try_place_force_majeure_hold(&s.buyer, &s.seller, &escrow_id)
        .is_err());
}

#[test]
fn test_end_without_hold_rejected() {
    let s = setup();
    let escrow_id = make_escrow(&s);

    assert!(s
        .client
        .try_end_force_majeure_hold(&s.buyer, &escrow_id)
        .is_err());
}

#[test]
fn test_only_escrow_parties_can_place_hold() {
    let s = setup();
    let escrow_id = make_escrow(&s);
    let stranger = Address::generate(&s.env);

    assert!(s
        .client
        .try_place_force_majeure_hold(&stranger, &s.seller, &escrow_id)
        .is_err());
}

#[test]
fn test_only_escrow_parties_can_end_hold() {
    let s = setup();
    let escrow_id = make_escrow(&s);
    let stranger = Address::generate(&s.env);

    s.client.place_force_majeure_hold(&s.buyer, &s.seller, &escrow_id);
    assert!(s
        .client
        .try_end_force_majeure_hold(&stranger, &escrow_id)
        .is_err());
}

#[test]
fn test_hold_on_terminal_escrow_rejected() {
    let s = setup();
    let escrow_id = make_escrow(&s);

    set_time(&s, 11_001);
    s.client.auto_release_expired(&escrow_id, &s.seller);

    assert!(s
        .client
        .try_place_force_majeure_hold(&s.buyer, &s.seller, &escrow_id)
        .is_err());
}
