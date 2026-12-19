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
    let token_admin = TokenAdminClient::new(env, token_addr);
    token_admin.mint(customer, &1_000_000);

    client.create_payment(
        customer, merchant, &500_000, token_addr, &None, &None, &None,
    )
}

fn reason(env: &Env) -> String {
    String::from_str(env, "Goods not received")
}

#[test]
fn test_default_cap_rejects_dispute_past_limit() {
    let (env, client, _admin, token_addr) = setup();
    let customer = Address::generate(&env);
    let merchant = Address::generate(&env);

    assert_eq!(client.get_max_open_disputes_per_customer(), 5);

    for _ in 0..5 {
        let pid = new_payment(&env, &client, &token_addr, &customer, &merchant);
        client.dispute_payment(&customer, &pid, &reason(&env));
    }
    assert_eq!(client.get_open_dispute_count(&customer), 5);

    let pid = new_payment(&env, &client, &token_addr, &customer, &merchant);
    let result = client.try_dispute_payment(&customer, &pid, &reason(&env));
    assert_eq!(result, Err(Ok(ExtError2::DisputeCapExceeded.into())));
    assert_eq!(client.get_open_dispute_count(&customer), 5);
    assert!(!client.is_disputed(&pid));
}

#[test]
fn test_admin_configured_cap_is_enforced() {
    let (env, client, admin, token_addr) = setup();
    let customer = Address::generate(&env);
    let merchant = Address::generate(&env);

    client.set_max_open_disputes_per_customer(&admin, &2);
    assert_eq!(client.get_max_open_disputes_per_customer(), 2);

    for _ in 0..2 {
        let pid = new_payment(&env, &client, &token_addr, &customer, &merchant);
        client.dispute_payment(&customer, &pid, &reason(&env));
    }

    let pid = new_payment(&env, &client, &token_addr, &customer, &merchant);
    let result = client.try_dispute_payment(&customer, &pid, &reason(&env));
    assert_eq!(result, Err(Ok(ExtError2::DisputeCapExceeded.into())));
}

#[test]
fn test_resolution_decreases_open_count_and_frees_slot() {
    let (env, client, admin, token_addr) = setup();
    let customer = Address::generate(&env);
    let merchant = Address::generate(&env);

    client.set_max_open_disputes_per_customer(&admin, &1);

    let pid_1 = new_payment(&env, &client, &token_addr, &customer, &merchant);
    client.dispute_payment(&customer, &pid_1, &reason(&env));
    assert_eq!(client.get_open_dispute_count(&customer), 1);

    let pid_2 = new_payment(&env, &client, &token_addr, &customer, &merchant);
    let blocked = client.try_dispute_payment(&customer, &pid_2, &reason(&env));
    assert_eq!(blocked, Err(Ok(ExtError2::DisputeCapExceeded.into())));

    client.resolve_dispute(&pid_1, &false);
    assert_eq!(client.get_open_dispute_count(&customer), 0);

    client.dispute_payment(&customer, &pid_2, &reason(&env));
    assert_eq!(client.get_open_dispute_count(&customer), 1);
}

#[test]
fn test_cap_is_scoped_per_customer() {
    let (env, client, admin, token_addr) = setup();
    let customer_a = Address::generate(&env);
    let customer_b = Address::generate(&env);
    let merchant = Address::generate(&env);

    client.set_max_open_disputes_per_customer(&admin, &1);

    let pid_a = new_payment(&env, &client, &token_addr, &customer_a, &merchant);
    client.dispute_payment(&customer_a, &pid_a, &reason(&env));

    let pid_b = new_payment(&env, &client, &token_addr, &customer_b, &merchant);
    client.dispute_payment(&customer_b, &pid_b, &reason(&env));

    assert_eq!(client.get_open_dispute_count(&customer_a), 1);
    assert_eq!(client.get_open_dispute_count(&customer_b), 1);
}

#[test]
#[should_panic(expected = "Max open disputes must be positive")]
fn test_set_max_open_disputes_rejects_zero() {
    let (_env, client, admin, _token_addr) = setup();
    client.set_max_open_disputes_per_customer(&admin, &0);
}

#[test]
#[should_panic(expected = "Only admin can set max open disputes")]
fn test_set_max_open_disputes_rejects_non_admin() {
    let (env, client, _admin, _token_addr) = setup();
    let not_admin = Address::generate(&env);
    client.set_max_open_disputes_per_customer(&not_admin, &3);
}
