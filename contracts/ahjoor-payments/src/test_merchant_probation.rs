#![cfg(test)]
use super::*;
use soroban_sdk::token::StellarAssetClient as TokenAdminClient;
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    Address, Env,
};

/// Sets the probation config before approving the merchant, so that the
/// approval starts a probation window.
fn setup<'a>(
    length_seconds: u64,
    volume_cap: i128,
) -> (
    Env,
    AhjoorPaymentsContractClient<'a>,
    Address,
    Address,
    Address,
    TokenAdminClient<'a>,
) {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set_timestamp(1_000);
    let contract_id = env.register(AhjoorPaymentsContract, ());
    let client = AhjoorPaymentsContractClient::new(&env, &contract_id);
    let admin = Address::generate(&env);
    let merchant = Address::generate(&env);
    let token_addr = env
        .register_stellar_asset_contract_v2(admin.clone())
        .address();
    let tac = TokenAdminClient::new(&env, &token_addr);
    client.initialize(&admin, &admin, &0u32);
    client.set_min_collateral(&0i128);
    client.set_merchant_probation_config(&admin, &length_seconds, &volume_cap);
    client.approve_merchant(&merchant);
    (env, client, admin, merchant, token_addr, tac)
}

#[test]
fn test_probation_status_inactive_for_unknown_merchant() {
    let (env, client, _admin, _merchant, _token, _tac) = setup(0, 0);
    let other = Address::generate(&env);
    let status = client.get_merchant_probation(&other);
    assert!(!status.active);
    assert_eq!(status.volume_used, 0);
}

#[test]
fn test_approval_starts_probation_with_configured_cap() {
    let (_env, client, _admin, merchant, _token, _tac) = setup(3_600, 500);
    let status = client.get_merchant_probation(&merchant);
    assert!(status.active);
    assert_eq!(status.started_at, 1_000);
    assert_eq!(status.ends_at, 4_600);
    assert_eq!(status.volume_cap, 500);
    assert_eq!(status.volume_used, 0);
}

#[test]
fn test_no_probation_when_disabled() {
    let (_env, client, _admin, merchant, _token, _tac) = setup(0, 0);
    assert!(!client.get_merchant_probation(&merchant).active);
}

#[test]
fn test_payment_above_probation_cap_rejected() {
    let (env, client, _admin, merchant, token_addr, tac) = setup(3_600, 100);
    let customer = Address::generate(&env);
    tac.mint(&customer, &10_000);

    let _p1 = client.create_payment(&customer, &merchant, &60, &token_addr, &None, &None, &None);
    assert_eq!(client.get_merchant_probation(&merchant).volume_used, 60);

    let rejected =
        client.try_create_payment(&customer, &merchant, &41, &token_addr, &None, &None, &None);
    assert_eq!(
        rejected.unwrap_err().unwrap(),
        ExtError::MerchantProbationCapExceeded.into()
    );

    // Exactly reaching the cap is allowed
    let _p2 = client.create_payment(&customer, &merchant, &40, &token_addr, &None, &None, &None);
    assert_eq!(client.get_merchant_probation(&merchant).volume_used, 100);
}

#[test]
fn test_probation_ends_automatically() {
    let (env, client, _admin, merchant, token_addr, tac) = setup(100, 10);
    let customer = Address::generate(&env);
    tac.mint(&customer, &10_000);

    env.ledger().set_timestamp(1_100);
    assert!(!client.get_merchant_probation(&merchant).active);

    // Probation over: payments above the old cap succeed
    let _p = client.create_payment(&customer, &merchant, &500, &token_addr, &None, &None, &None);
}

#[test]
fn test_admin_can_end_probation_early() {
    let (env, client, admin, merchant, token_addr, tac) = setup(3_600, 10);
    let customer = Address::generate(&env);
    tac.mint(&customer, &10_000);

    assert!(client.get_merchant_probation(&merchant).active);
    client.end_merchant_probation(&admin, &merchant);
    assert!(!client.get_merchant_probation(&merchant).active);

    let _p = client.create_payment(&customer, &merchant, &500, &token_addr, &None, &None, &None);
}

#[test]
fn test_ending_finished_probation_rejected() {
    let (env, client, admin, merchant, _token, _tac) = setup(100, 10);
    env.ledger().set_timestamp(1_100);
    assert!(client
        .try_end_merchant_probation(&admin, &merchant)
        .is_err());
}
