#![cfg(test)]
use super::*;
use soroban_sdk::token::StellarAssetClient as TokenAdminClient;
use soroban_sdk::{testutils::Address as _, Address, Env, String};

fn setup() -> (Env, AhjoorPaymentsContractClient<'static>, Address, Address) {
    let env = Env::default();
    env.mock_all_auths();

    let contract_id = env.register(AhjoorPaymentsContract, ());
    let client = AhjoorPaymentsContractClient::new(&env, &contract_id);

    let admin = Address::generate(&env);
    let fee_recipient = Address::generate(&env);
    let token_addr = env
        .register_stellar_asset_contract_v2(admin.clone())
        .address();

    client.initialize(&admin, &fee_recipient, &0);

    (env, client, admin, token_addr)
}

fn new_payment(
    env: &Env,
    client: &AhjoorPaymentsContractClient<'static>,
    token_addr: &Address,
    customer: &Address,
    merchant: &Address,
) -> u32 {
    TokenAdminClient::new(env, token_addr).mint(customer, &1_000_000);
    client.create_payment(customer, merchant, &100_000, token_addr, &None, &None, &None)
}

fn dispute(env: &Env, client: &AhjoorPaymentsContractClient<'static>, customer: &Address, payment_id: u32) {
    client.dispute_payment(customer, &payment_id, &String::from_str(env, "Not as described"));
}

#[test]
fn test_ratio_counts_disputes_and_completed_payments() {
    let (env, client, _admin, token_addr) = setup();
    let customer = Address::generate(&env);
    let merchant = Address::generate(&env);

    let paid = new_payment(&env, &client, &token_addr, &customer, &merchant);
    client.complete_payment(&paid);
    let disputed = new_payment(&env, &client, &token_addr, &customer, &merchant);
    dispute(&env, &client, &customer, disputed);

    let ratio = client.get_merchant_dispute_ratio(&merchant);
    assert_eq!(ratio.disputes, 1);
    assert_eq!(ratio.completed, 1);
    assert_eq!(ratio.ratio_bps, 5_000);
    assert!(!ratio.flagged);
}

#[test]
fn test_ratio_is_zero_without_sample() {
    let (env, client, _admin, _token_addr) = setup();
    let merchant = Address::generate(&env);

    let ratio = client.get_merchant_dispute_ratio(&merchant);
    assert_eq!(ratio.disputes, 0);
    assert_eq!(ratio.completed, 0);
    assert_eq!(ratio.ratio_bps, 0);
    assert!(!ratio.flagged);
}

#[test]
fn test_threshold_flags_merchant_once_sample_is_met() {
    let (env, client, admin, token_addr) = setup();
    let customer = Address::generate(&env);
    let merchant = Address::generate(&env);

    client.set_dispute_ratio_config(&admin, &5_000, &2, &0);

    let paid = new_payment(&env, &client, &token_addr, &customer, &merchant);
    client.complete_payment(&paid);
    let disputed = new_payment(&env, &client, &token_addr, &customer, &merchant);
    dispute(&env, &client, &customer, disputed);

    let ratio = client.get_merchant_dispute_ratio(&merchant);
    assert!(ratio.flagged);
    assert_eq!(ratio.ratio_bps, 5_000);
    // Flag only: merchant keeps operating.
    assert_eq!(client.get_merchant_status(&merchant), MerchantStatus::Active);
}

#[test]
fn test_below_min_sample_is_not_flagged() {
    let (env, client, admin, token_addr) = setup();
    let customer = Address::generate(&env);
    let merchant = Address::generate(&env);

    client.set_dispute_ratio_config(&admin, &5_000, &3, &0);

    let disputed = new_payment(&env, &client, &token_addr, &customer, &merchant);
    dispute(&env, &client, &customer, disputed);

    let ratio = client.get_merchant_dispute_ratio(&merchant);
    assert_eq!(ratio.ratio_bps, 10_000);
    assert!(!ratio.flagged);
}

#[test]
fn test_threshold_breach_auto_suspends_when_configured() {
    let (env, client, admin, token_addr) = setup();
    let customer = Address::generate(&env);
    let merchant = Address::generate(&env);

    client.set_dispute_ratio_config(&admin, &5_000, &1, &3_600);

    let disputed = new_payment(&env, &client, &token_addr, &customer, &merchant);
    dispute(&env, &client, &customer, disputed);

    assert!(client.get_merchant_dispute_ratio(&merchant).flagged);
    assert_eq!(client.get_merchant_status(&merchant), MerchantStatus::Suspended);

    TokenAdminClient::new(&env, &token_addr).mint(&customer, &1_000_000);
    let result = client.try_create_payment(&customer, &merchant, &100_000, &token_addr, &None, &None, &None);
    assert!(result.is_err());
}

#[test]
fn test_disabled_threshold_never_flags() {
    let (env, client, admin, token_addr) = setup();
    let customer = Address::generate(&env);
    let merchant = Address::generate(&env);

    client.set_dispute_ratio_config(&admin, &0, &1, &3_600);

    let disputed = new_payment(&env, &client, &token_addr, &customer, &merchant);
    dispute(&env, &client, &customer, disputed);

    assert!(!client.get_merchant_dispute_ratio(&merchant).flagged);
    assert_eq!(client.get_merchant_status(&merchant), MerchantStatus::Active);
}

#[test]
fn test_only_admin_can_set_config() {
    let (env, client, _admin, _token_addr) = setup();
    let stranger = Address::generate(&env);

    let result = client.try_set_dispute_ratio_config(&stranger, &5_000, &1, &0);
    assert!(result.is_err());
    assert!(client.get_dispute_ratio_config().is_none());
}

#[test]
fn test_config_round_trips() {
    let (_env, client, admin, _token_addr) = setup();

    client.set_dispute_ratio_config(&admin, &2_500, &10, &86_400);
    let config = client.get_dispute_ratio_config().unwrap();
    assert_eq!(config.threshold_bps, 2_500);
    assert_eq!(config.min_sample_size, 10);
    assert_eq!(config.auto_suspend_seconds, 86_400);
}
