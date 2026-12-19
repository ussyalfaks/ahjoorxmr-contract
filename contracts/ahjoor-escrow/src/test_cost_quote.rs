#![cfg(test)]
use super::*;
use soroban_sdk::token::Client as TokenClient;
use soroban_sdk::token::StellarAssetClient as TokenAdminClient;
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    Address, BytesN, Env, String, Vec,
};

struct Setup<'a> {
    env: Env,
    client: AhjoorEscrowContractClient<'a>,
    admin: Address,
    token_addr: Address,
    token_client: TokenClient<'a>,
    token_admin: TokenAdminClient<'a>,
}

fn setup<'a>() -> Setup<'a> {
    let env = Env::default();
    env.mock_all_auths();

    let contract_id = env.register(AhjoorEscrowContract, ());
    let client = AhjoorEscrowContractClient::new(&env, &contract_id);
    let admin = Address::generate(&env);
    let token_addr = env
        .register_stellar_asset_contract_v2(admin.clone())
        .address();
    let token_client = TokenClient::new(&env, &token_addr);
    let token_admin = TokenAdminClient::new(&env, &token_addr);

    client.initialize(&admin);
    client.add_allowed_token(&admin, &token_addr);

    Setup {
        env,
        client,
        admin,
        token_addr,
        token_client,
        token_admin,
    }
}

fn no_options() -> EscrowCostOptions {
    EscrowCostOptions {
        arbiter_fee_bps: None,
        creation_bond: None,
        insurance_contribution: None,
    }
}

fn features(bond: Option<i128>, deadline_ledgers: Option<u32>) -> EscrowFeatureOpts {
    EscrowFeatureOpts {
        min_funding_threshold: None,
        parent_escrow_id: None,
        creation_bond: bond,
        funding_deadline_ledgers: deadline_ledgers,
    }
}

#[test]
fn test_quote_reports_each_component() {
    let s = setup();
    s.client.update_protocol_fee(
        &s.admin,
        &100u32,
        &Address::generate(&s.env),
    );
    s.client.set_default_arbiter_fee_bps(&s.admin, &200u32);

    let quote = s.client.quote_escrow_costs(&1_000, &s.token_addr, &EscrowCostOptions {
        arbiter_fee_bps: None,
        creation_bond: Some(50),
        insurance_contribution: Some(30),
    });

    assert_eq!(quote.amount, 1_000);
    assert_eq!(quote.protocol_fee, 10);
    assert_eq!(quote.arbiter_fee, 20);
    assert_eq!(quote.creation_bond, 50);
    assert_eq!(quote.insurance_contribution, 30);
    assert_eq!(quote.total_due_at_creation, 1_080);
}

#[test]
fn test_quote_arbiter_override_takes_precedence() {
    let s = setup();
    s.client.set_default_arbiter_fee_bps(&s.admin, &200u32);

    let quote = s.client.quote_escrow_costs(&1_000, &s.token_addr, &EscrowCostOptions {
        arbiter_fee_bps: Some(500),
        creation_bond: None,
        insurance_contribution: None,
    });
    assert_eq!(quote.arbiter_fee, 50);
    assert_eq!(quote.total_due_at_creation, 1_000);
}

#[test]
fn test_quote_rejects_invalid_inputs() {
    let s = setup();
    assert!(s
        .client
        .try_quote_escrow_costs(&0, &s.token_addr, &no_options())
        .is_err());
    assert!(s
        .client
        .try_quote_escrow_costs(&1_000, &s.token_addr, &EscrowCostOptions {
            arbiter_fee_bps: Some(1_001),
            creation_bond: None,
            insurance_contribution: None,
        })
        .is_err());
    assert!(s
        .client
        .try_quote_escrow_costs(&1_000, &s.token_addr, &EscrowCostOptions {
            arbiter_fee_bps: None,
            creation_bond: Some(0),
            insurance_contribution: None,
        })
        .is_err());
    assert!(s
        .client
        .try_quote_escrow_costs(&1_000, &s.token_addr, &EscrowCostOptions {
            arbiter_fee_bps: None,
            creation_bond: None,
            insurance_contribution: Some(0),
        })
        .is_err());
}

#[test]
fn test_quote_matches_dispute_lifecycle_balances() {
    let s = setup();
    let buyer = Address::generate(&s.env);
    let seller = Address::generate(&s.env);
    let arbiter = Address::generate(&s.env);
    let fee_recipient = Address::generate(&s.env);
    s.token_admin.mint(&buyer, &10_000);
    s.client.update_protocol_fee(&s.admin, &100u32, &fee_recipient);
    s.client.set_default_arbiter_fee_bps(&s.admin, &200u32);

    let quote = s
        .client
        .quote_escrow_costs(&1_000, &s.token_addr, &no_options());
    assert_eq!(quote.protocol_fee, 10);
    assert_eq!(quote.arbiter_fee, 20);

    let buyer_before = s.token_client.balance(&buyer);
    let deadline = s.env.ledger().timestamp() + 1_000;
    let id = s.client.create_escrow(
        &buyer,
        &seller,
        &arbiter,
        &quote.amount,
        &s.token_addr,
        &deadline,
        &None,
        &Vec::new(&s.env),
        &false,
        &0u32,
    );
    assert_eq!(
        buyer_before - s.token_client.balance(&buyer),
        quote.total_due_at_creation
    );

    s.client.dispute_escrow(
        &buyer,
        &id,
        &String::from_str(&s.env, "Issue"),
        &1_000,
    );
    s.client.resolve_dispute(
        &arbiter,
        &id,
        &0u32,
        &BytesN::from_array(&s.env, &[0u8; 32]),
    );

    assert_eq!(s.token_client.balance(&arbiter), quote.arbiter_fee);
    assert_eq!(s.client.get_accrued_fees(&s.token_addr), quote.protocol_fee);
    assert_eq!(
        s.token_client.balance(&seller),
        quote.amount - quote.protocol_fee - quote.arbiter_fee
    );
    assert_eq!(s.token_client.balance(&s.client.address), 0);
}

#[test]
fn test_quote_matches_bond_insurance_release_lifecycle() {
    let s = setup();
    let buyer = Address::generate(&s.env);
    let seller = Address::generate(&s.env);
    let arbiter = Address::generate(&s.env);
    s.token_admin.mint(&buyer, &5_000);
    s.client.set_insurance_config(&s.admin, &s.token_addr, &7u64);
    s.client.update_protocol_fee(&s.admin, &100u32, &Address::generate(&s.env));

    let quote = s.client.quote_escrow_costs(&1_000, &s.token_addr, &EscrowCostOptions {
        arbiter_fee_bps: None,
        creation_bond: Some(50),
        insurance_contribution: Some(200),
    });
    assert_eq!(quote.total_due_at_creation, 1_250);

    let buyer_before = s.token_client.balance(&buyer);
    let deadline = s.env.ledger().timestamp() + 1_000;
    let id = s.client.create_escrow_with_features(
        &buyer,
        &seller,
        &arbiter,
        &quote.amount,
        &s.token_addr,
        &deadline,
        &None,
        &features(Some(quote.creation_bond), Some(100)),
    );
    s.client.contribute_to_insurance(&buyer, &quote.insurance_contribution);
    s.client.fund_escrow(&buyer, &id, &quote.amount);

    // Everything the quote promised was paid up front.
    assert_eq!(
        buyer_before - s.token_client.balance(&buyer),
        quote.total_due_at_creation
    );
    assert_eq!(s.client.get_insurance_pool(), quote.insurance_contribution);

    s.client.release_escrow(&buyer, &id);

    // Release refunds the bond and pays the seller the full principal.
    // No protocol or arbiter fee is taken on release without a sponsorship.
    assert_eq!(s.token_client.balance(&seller), quote.amount);
    assert_eq!(s.client.get_accrued_fees(&s.token_addr), 0);
    assert_eq!(
        buyer_before - s.token_client.balance(&buyer),
        quote.amount + quote.insurance_contribution
    );
}
