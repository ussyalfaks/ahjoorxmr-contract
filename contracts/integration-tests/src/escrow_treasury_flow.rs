use ahjoor_escrow::{AhjoorEscrowContract, AhjoorEscrowContractClient};
use ahjoor_treasury::{Share, TreasuryContract, TreasuryContractClient};
use soroban_sdk::{
    testutils::{Address as _, Ledger, LedgerInfo},
    token, Address, Env, Vec,
};

#[test]
fn test_escrow_release_fees_distributed_by_treasury() {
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
    let buyer = Address::generate(&env);
    let seller = Address::generate(&env);
    let arbiter = Address::generate(&env);
    let sponsor = Address::generate(&env);
    let dev_fund = Address::generate(&env);
    let ops_fund = Address::generate(&env);

    let token_addr = env
        .register_stellar_asset_contract_v2(admin.clone())
        .address();
    let token = token::Client::new(&env, &token_addr);
    let token_admin = token::StellarAssetClient::new(&env, &token_addr);
    token_admin.mint(&buyer, &1_000);
    token_admin.mint(&sponsor, &1_000);

    let escrow_id_addr = env.register(AhjoorEscrowContract, ());
    let escrow = AhjoorEscrowContractClient::new(&env, &escrow_id_addr);
    escrow.initialize(&admin);
    escrow.add_allowed_token(&admin, &token_addr);

    let treasury_id = env.register(TreasuryContract, ());
    let treasury = TreasuryContractClient::new(&env, &treasury_id);
    treasury.initialize(&admin);
    let mut shares = Vec::new(&env);
    shares.push_back(Share { recipient: dev_fund.clone(), bps: 6_000 });
    shares.push_back(Share { recipient: ops_fund.clone(), bps: 4_000 });
    treasury.set_distribution(&admin, &shares);

    escrow.set_fee_treasury(&admin, &Some(treasury_id.clone()));
    assert_eq!(escrow.get_fee_treasury(), Some(treasury_id.clone()));

    // 1% protocol fee on a 1 000 escrow = 10, covered by the sponsor on release.
    escrow.update_protocol_fee(&admin, &100, &Address::generate(&env));
    let deadline = env.ledger().timestamp() + 1_000;
    let escrow_id = escrow.create_escrow(
        &buyer,
        &seller,
        &arbiter,
        &1_000,
        &token_addr,
        &deadline,
        &None,
        &Vec::new(&env),
        &false,
        &0u32,
    );
    escrow.sponsor_escrow_fee(&sponsor, &escrow_id);

    escrow.release_escrow(&buyer, &escrow_id);

    // Fee left the escrow for the treasury instead of accruing.
    assert_eq!(escrow.get_accrued_fees(&token_addr), 0);
    assert_eq!(token.balance(&treasury_id), 10);
    assert_eq!(token.balance(&seller), 1_000);

    let payout = treasury.distribute(&token_addr);
    assert_eq!(payout, 10);
    assert_eq!(token.balance(&dev_fund), 6);
    assert_eq!(token.balance(&ops_fund), 4);
    assert_eq!(token.balance(&treasury_id), 0);
}
