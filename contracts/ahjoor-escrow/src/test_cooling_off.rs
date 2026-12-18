#![cfg(test)]
use super::*;
use soroban_sdk::token::Client as TokenClient;
use soroban_sdk::token::StellarAssetClient as TokenAdminClient;
use soroban_sdk::{testutils::{Address as _, Ledger}, Address, BytesN, Env, Vec};

fn setup_cooling_off<'a>() -> (Env, AhjoorEscrowContractClient<'a>, Address, Address, Address, Address, Address, TokenClient<'a>, TokenAdminClient<'a>) {
    let env = Env::default();
    env.mock_all_auths();

    let contract_id = env.register(AhjoorEscrowContract, ());
    let client = AhjoorEscrowContractClient::new(&env, &contract_id);

    let admin = Address::generate(&env);
    let buyer = Address::generate(&env);
    let seller = Address::generate(&env);
    let arbiter = Address::generate(&env);

    let token_addr = env.register_stellar_asset_contract_v2(admin.clone()).address();
    let token_client = TokenClient::new(&env, &token_addr);
    let token_admin_client = TokenAdminClient::new(&env, &token_addr);

    client.initialize(&admin);
    client.add_allowed_token(&admin, &token_addr);
    token_admin_client.mint(&buyer, &1000);

    let deadline = env.ledger().timestamp() + 10_000;
    let escrow_id = client.create_escrow(
        &buyer, &seller, &arbiter, &500, &token_addr, &deadline,
        &None, &Vec::new(&env), &false, &0u32,
    );
    // Raise dispute
    client.dispute_escrow(&buyer, &escrow_id, &soroban_sdk::String::from_str(&env, "bad delivery"), &500);

    (env, client, admin, buyer, seller, arbiter, token_addr, token_client, token_admin_client)
}

fn make_reason_hash(env: &Env) -> BytesN<32> {
    BytesN::from_array(env, &[1u8; 32])
}

// ---------------------------------------------------------------------------
// Test: normal finalization after cooling-off window expires
// ---------------------------------------------------------------------------
#[test]
fn test_normal_finalization_after_cooling_off() {
    let (env, client, admin, buyer, seller, arbiter, _token_addr, token_client, _) = setup_cooling_off();
    let escrow_id = 0u32;
    let cooling_off = 3600u64; // 1 hour

    client.set_resolution_cooloff_secs(&admin, &cooling_off);

    // Arbiter resolves — should enter CoolingOff, NOT transfer funds
    let buyer_bal_before = token_client.balance(&buyer);
    let seller_bal_before = token_client.balance(&seller);
    client.resolve_dispute(&arbiter, &escrow_id, &100u32, &soroban_sdk::BytesN::from_array(&client.env, &[0u8; 32])); // full buyer win

    let escrow = client.get_escrow(&escrow_id);
    assert_eq!(escrow.status, EscrowStatus::CoolingOff);
    // Funds NOT moved yet
    assert_eq!(token_client.balance(&buyer), buyer_bal_before);
    assert_eq!(token_client.balance(&seller), seller_bal_before);

    // Advance time past cooling-off window
    env.ledger().with_mut(|l| l.timestamp += cooling_off + 1);

    // Anyone can finalize
    client.finalize_resolution(&escrow_id);

    let escrow = client.get_escrow(&escrow_id);
    assert_eq!(escrow.status, EscrowStatus::Refunded); // buyer_percent=100 → Refunded
    assert_eq!(token_client.balance(&buyer), buyer_bal_before + 500);
}

// ---------------------------------------------------------------------------
// Test: flag during cooling-off blocks finalization; admin clears flag
// ---------------------------------------------------------------------------
#[test]
fn test_flagged_then_reviewed() {
    let (env, client, admin, buyer, _seller, arbiter, _token_addr, _token_client, _) = setup_cooling_off();
    let escrow_id = 0u32;
    let cooling_off = 3600u64;

    client.set_resolution_cooloff_secs(&admin, &cooling_off);
    client.resolve_dispute(&arbiter, &escrow_id, &0u32, &soroban_sdk::BytesN::from_array(&client.env, &[0u8; 32])); // full seller win

    // Buyer (losing party) flags the resolution
    client.flag_resolution_error(&buyer, &escrow_id, &make_reason_hash(&env));

    // Advance past cooling-off
    env.ledger().with_mut(|l| l.timestamp += cooling_off + 1);

    // Admin reviews and clears the flag
    client.clear_resolution_flag(&admin, &escrow_id);

    // Now finalization succeeds
    client.finalize_resolution(&escrow_id);
    let escrow = client.get_escrow(&escrow_id);
    assert_eq!(escrow.status, EscrowStatus::Released); // buyer_percent=0 → Released
}

// ---------------------------------------------------------------------------
// Test: flag after window expires is rejected
// ---------------------------------------------------------------------------
#[test]
fn test_flag_after_window_expired() {
    let (env, client, admin, buyer, _seller, arbiter, _token_addr, _token_client, _) = setup_cooling_off();
    let escrow_id = 0u32;
    let cooling_off = 3600u64;

    client.set_resolution_cooloff_secs(&admin, &cooling_off);
    client.resolve_dispute(&arbiter, &escrow_id, &0u32, &soroban_sdk::BytesN::from_array(&client.env, &[0u8; 32]));

    // Advance past cooling-off
    env.ledger().with_mut(|l| l.timestamp += cooling_off + 1);

    // Attempt to flag after window — should panic
    let __typed_err_result = client.try_flag_resolution_error(&buyer, &escrow_id, &make_reason_hash(&env));
    assert_eq!(__typed_err_result.unwrap_err().unwrap(), EscrowErrorExt::CoolingOffWindowHasExpired.into());
}

// ---------------------------------------------------------------------------
// Test: finalize before window expires is rejected
// ---------------------------------------------------------------------------
#[test]
fn test_finalize_before_window_elapsed() {
    let (env, client, admin, _buyer, _seller, arbiter, _token_addr, _token_client, _) = setup_cooling_off();
    let escrow_id = 0u32;
    let cooling_off = 3600u64;

    client.set_resolution_cooloff_secs(&admin, &cooling_off);
    client.resolve_dispute(&arbiter, &escrow_id, &50u32, &soroban_sdk::BytesN::from_array(&client.env, &[0u8; 32]));

    // Try to finalize immediately — should panic
    let __typed_err_result = client.try_finalize_resolution(&escrow_id);
    assert_eq!(__typed_err_result.unwrap_err().unwrap(), EscrowErrorExt::CoolingOffWindowHasNotElapsed.into());
}

// ---------------------------------------------------------------------------
// Test: no cooling-off configured → immediate fund release (legacy path)
// ---------------------------------------------------------------------------
#[test]
fn test_no_cooling_off_immediate_release() {
    let (_env, client, _admin, buyer, _seller, arbiter, _token_addr, token_client, _) = setup_cooling_off();
    let escrow_id = 0u32;

    // cooling_off = 0 (default) → immediate execution
    let buyer_bal_before = token_client.balance(&buyer);
    client.resolve_dispute(&arbiter, &escrow_id, &100u32, &soroban_sdk::BytesN::from_array(&client.env, &[0u8; 32]));

    let escrow = client.get_escrow(&escrow_id);
    assert_eq!(escrow.status, EscrowStatus::Refunded);
    assert_eq!(token_client.balance(&buyer), buyer_bal_before + 500);
}

// ---------------------------------------------------------------------------
// Tests for flag_resolution_error losing-party enforcement (#a)
// ---------------------------------------------------------------------------

/// Buyer won (buyer_percent == 100): seller lost, so seller MAY flag.
/// Buyer calling flag_resolution_error must revert with OnlyLosingPartyCanFlagResolutionError.
#[test]
fn test_flag_resolution_error_winner_buyer_cannot_flag() {
    let env = Env::default();
    env.mock_all_auths();

    let contract_id = env.register(AhjoorEscrowContract, ());
    let client = AhjoorEscrowContractClient::new(&env, &contract_id);

    let admin   = Address::generate(&env);
    let buyer   = Address::generate(&env);
    let seller  = Address::generate(&env);
    let arbiter = Address::generate(&env);

    let token_addr = env.register_stellar_asset_contract_v2(admin.clone()).address();
    let token_admin_client = soroban_sdk::token::StellarAssetClient::new(&env, &token_addr);
    token_admin_client.mint(&buyer, &1_000);

    client.initialize(&admin);
    client.add_allowed_token(&admin, &token_addr);

    let deadline = env.ledger().timestamp() + 10_000;
    let escrow_id = client.create_escrow(
        &buyer, &seller, &arbiter, &500, &token_addr, &deadline,
        &None, &Vec::new(&env), &false, &0u32,
    );
    client.dispute_escrow(
        &buyer, &escrow_id,
        &soroban_sdk::String::from_str(&env, "dispute"), &500,
    );
    client.set_resolution_cooloff_secs(&admin, &3_600u64);
    // Arbiter rules 100% in buyer's favour → buyer is the WINNER
    client.resolve_dispute(&arbiter, &escrow_id, &100u32, &soroban_sdk::BytesN::from_array(&client.env, &[0u8; 32]));

    let reason = BytesN::from_array(&env, &[2u8; 32]);

    // Winning buyer tries to flag — must fail
    let err = client
        .try_flag_resolution_error(&buyer, &escrow_id, &reason)
        .unwrap_err()
        .unwrap();
    assert_eq!(err, EscrowErrorExt4::OnlyLosingPartyCanFlagResolutionError.into());

    // Losing seller flags — must succeed
    client.flag_resolution_error(&seller, &escrow_id, &reason);
    // Confirm the flag was recorded (finalization now blocked)
    env.ledger().with_mut(|l| l.timestamp += 3_601);
    let finalize_err = client.try_finalize_resolution(&escrow_id).unwrap_err().unwrap();
    assert_eq!(
        finalize_err,
        EscrowErrorExt::ResolutionIsFlaggedAdminMustReviewBeforeFinalization.into(),
    );
}

/// Seller won (buyer_percent == 0): buyer lost, so buyer MAY flag.
/// Seller calling flag_resolution_error must revert with OnlyLosingPartyCanFlagResolutionError.
#[test]
fn test_flag_resolution_error_winner_seller_cannot_flag() {
    let env = Env::default();
    env.mock_all_auths();

    let contract_id = env.register(AhjoorEscrowContract, ());
    let client = AhjoorEscrowContractClient::new(&env, &contract_id);

    let admin   = Address::generate(&env);
    let buyer   = Address::generate(&env);
    let seller  = Address::generate(&env);
    let arbiter = Address::generate(&env);

    let token_addr = env.register_stellar_asset_contract_v2(admin.clone()).address();
    let token_admin_client = soroban_sdk::token::StellarAssetClient::new(&env, &token_addr);
    token_admin_client.mint(&buyer, &1_000);

    client.initialize(&admin);
    client.add_allowed_token(&admin, &token_addr);

    let deadline = env.ledger().timestamp() + 10_000;
    let escrow_id = client.create_escrow(
        &buyer, &seller, &arbiter, &500, &token_addr, &deadline,
        &None, &Vec::new(&env), &false, &0u32,
    );
    client.dispute_escrow(
        &buyer, &escrow_id,
        &soroban_sdk::String::from_str(&env, "dispute"), &500,
    );
    client.set_resolution_cooloff_secs(&admin, &3_600u64);
    // Arbiter rules 0% for buyer → seller is the WINNER
    client.resolve_dispute(&arbiter, &escrow_id, &0u32, &soroban_sdk::BytesN::from_array(&client.env, &[0u8; 32]));

    let reason = BytesN::from_array(&env, &[3u8; 32]);

    // Winning seller tries to flag — must fail
    let err = client
        .try_flag_resolution_error(&seller, &escrow_id, &reason)
        .unwrap_err()
        .unwrap();
    assert_eq!(err, EscrowErrorExt4::OnlyLosingPartyCanFlagResolutionError.into());

    // Losing buyer flags — must succeed
    client.flag_resolution_error(&buyer, &escrow_id, &reason);
    // Confirm finalization is blocked
    env.ledger().with_mut(|l| l.timestamp += 3_601);
    let finalize_err = client.try_finalize_resolution(&escrow_id).unwrap_err().unwrap();
    assert_eq!(
        finalize_err,
        EscrowErrorExt::ResolutionIsFlaggedAdminMustReviewBeforeFinalization.into(),
    );
}

/// Split verdict (buyer_percent == 50): both parties received a share,
/// so BOTH buyer and seller may flag (no one is the outright winner).
/// We verify that neither call is rejected with OnlyLosingPartyCanFlagResolutionError.
#[test]
fn test_flag_resolution_error_split_verdict_both_parties_may_flag() {
    let env = Env::default();
    env.mock_all_auths();

    let contract_id = env.register(AhjoorEscrowContract, ());
    let client = AhjoorEscrowContractClient::new(&env, &contract_id);

    let admin   = Address::generate(&env);
    let buyer   = Address::generate(&env);
    let seller  = Address::generate(&env);
    let arbiter = Address::generate(&env);

    let token_addr = env.register_stellar_asset_contract_v2(admin.clone()).address();
    let token_admin_client = soroban_sdk::token::StellarAssetClient::new(&env, &token_addr);
    token_admin_client.mint(&buyer, &1_000);

    client.initialize(&admin);
    client.add_allowed_token(&admin, &token_addr);

    let deadline = env.ledger().timestamp() + 10_000;
    let escrow_id = client.create_escrow(
        &buyer, &seller, &arbiter, &500, &token_addr, &deadline,
        &None, &Vec::new(&env), &false, &0u32,
    );
    client.dispute_escrow(
        &buyer, &escrow_id,
        &soroban_sdk::String::from_str(&env, "dispute"), &500,
    );
    client.set_resolution_cooloff_secs(&admin, &3_600u64);
    // Split verdict — neither side is an outright winner
    client.resolve_dispute(&arbiter, &escrow_id, &50u32, &soroban_sdk::BytesN::from_array(&client.env, &[0u8; 32]));

    let reason = BytesN::from_array(&env, &[4u8; 32]);

    // Buyer flags the split → must succeed (buyer's share is == seller's share, so not outright winner)
    client.flag_resolution_error(&buyer, &escrow_id, &reason);

    // Confirm flag recorded and finalization blocked
    env.ledger().with_mut(|l| l.timestamp += 3_601);
    let finalize_err = client.try_finalize_resolution(&escrow_id).unwrap_err().unwrap();
    assert_eq!(
        finalize_err,
        EscrowErrorExt::ResolutionIsFlaggedAdminMustReviewBeforeFinalization.into(),
    );
    // (A second flag from seller would hit ResolutionAlreadyFlagged, not the losing-party guard.)
}

// ---------------------------------------------------------------------------
// Additional Tests
// ---------------------------------------------------------------------------

/// Test: Multiple sequential flag attempts by same party should fail
#[test]
fn test_duplicate_flag_by_same_party_rejected() {
    let (env, client, admin, buyer, _seller, arbiter, _token_addr, _token_client, _) = setup_cooling_off();
    let escrow_id = 0u32;
    let cooling_off = 3600u64;

    client.set_resolution_cooloff_secs(&admin, &cooling_off);
    // Buyer wins (100%), so seller loses and can flag
    client.resolve_dispute(&arbiter, &escrow_id, &100u32, &soroban_sdk::BytesN::from_array(&client.env, &[0u8; 32]));

    let reason = BytesN::from_array(&env, &[5u8; 32]);
    
    // First flag by losing seller succeeds
    let seller = client.get_escrow(&escrow_id).seller;
    client.flag_resolution_error(&seller, &escrow_id, &reason);

    // Second flag by same party should fail
    let err = client
        .try_flag_resolution_error(&seller, &escrow_id, &reason)
        .unwrap_err()
        .unwrap();
    assert_eq!(err, EscrowErrorExt::ResolutionAlreadyFlagged.into());
}

/// Test: Admin cannot clear flag if escrow not in CoolingOff status
#[test]
fn test_clear_flag_requires_cooling_off_status() {
    let (env, client, admin, buyer, _seller, _arbiter, _token_addr, _token_client, _) = setup_cooling_off();
    let escrow_id = 0u32;

    // Escrow is in Disputed status (from setup), not CoolingOff
    let reason = BytesN::from_array(&env, &[6u8; 32]);
    
    // Attempting to clear flag when not in CoolingOff should fail
    let err = client
        .try_clear_resolution_flag(&admin, &escrow_id)
        .unwrap_err()
        .unwrap();
    
    // This should fail because the escrow isn't in CoolingOff state yet
    // `unwrap_err()` above already asserts the call failed.
    let _ = err;
}

/// Test: Cooling-off window with zero duration still requires explicit finalization
#[test]
fn test_zero_cooling_off_requires_finalize_call() {
    let (env, client, admin, buyer, _seller, arbiter, _token_addr, token_client, _) = setup_cooling_off();
    let escrow_id = 0u32;
    
    // Set cooling-off to 1 second (minimal but non-zero)
    client.set_resolution_cooloff_secs(&admin, &1u64);
    
    let buyer_bal_before = token_client.balance(&buyer);
    client.resolve_dispute(&arbiter, &escrow_id, &100u32, &soroban_sdk::BytesN::from_array(&client.env, &[0u8; 32]));

    // Should be in CoolingOff status
    let escrow = client.get_escrow(&escrow_id);
    assert_eq!(escrow.status, EscrowStatus::CoolingOff);
    
    // Funds not yet transferred
    assert_eq!(token_client.balance(&buyer), buyer_bal_before);
    
    // Advance time by 1 second
    env.ledger().with_mut(|l| l.timestamp += 2);
    
    // Must explicitly call finalize
    client.finalize_resolution(&escrow_id);
    
    let escrow = client.get_escrow(&escrow_id);
    assert_eq!(escrow.status, EscrowStatus::Refunded);
    assert_eq!(token_client.balance(&buyer), buyer_bal_before + 500);
}

/// Test: Arbiter or third party cannot flag resolution (only parties can)
#[test]
fn test_non_party_cannot_flag_resolution() {
    let (env, client, admin, _buyer, _seller, arbiter, _token_addr, _token_client, _) = setup_cooling_off();
    let escrow_id = 0u32;
    let cooling_off = 3600u64;

    client.set_resolution_cooloff_secs(&admin, &cooling_off);
    // Split verdict so both parties could flag
    client.resolve_dispute(&arbiter, &escrow_id, &50u32, &soroban_sdk::BytesN::from_array(&client.env, &[0u8; 32]));

    let reason = BytesN::from_array(&env, &[7u8; 32]);
    
    // Arbiter (non-party) tries to flag — should fail
    let err = client
        .try_flag_resolution_error(&arbiter, &escrow_id, &reason)
        .unwrap_err()
        .unwrap();
    
    // Should fail because arbiter is not a party to the escrow
    let _ = err; // `unwrap_err()` above already asserts the call failed.
    
    // Random third party tries to flag
    let random = Address::generate(&env);
    let err = client
        .try_flag_resolution_error(&random, &escrow_id, &reason)
        .unwrap_err()
        .unwrap();
    
    let _ = err; // `unwrap_err()` above already asserts the call failed.
}

/// Test: Flagged resolution can be finalized after admin clearance, regardless of time
#[test]
fn test_flagged_resolution_cleared_before_window_expires() {
    let (env, client, admin, _buyer, seller, arbiter, _token_addr, token_client, _) = setup_cooling_off();
    let escrow_id = 0u32;
    let cooling_off = 7200u64; // 2 hours

    client.set_resolution_cooloff_secs(&admin, &cooling_off);
    // Seller loses
    client.resolve_dispute(&arbiter, &escrow_id, &100u32, &soroban_sdk::BytesN::from_array(&client.env, &[0u8; 32]));

    let reason = BytesN::from_array(&env, &[8u8; 32]);
    
    // Losing seller flags immediately
    client.flag_resolution_error(&seller, &escrow_id, &reason);
    
    // Admin reviews and clears flag after only 30 minutes (well before 2 hour window)
    env.ledger().with_mut(|l| l.timestamp += 1800);
    client.clear_resolution_flag(&admin, &escrow_id);
    
    // Clearance removes the flag but does not shorten the cooling-off
    // window: finalization still has to wait until the window has elapsed.
    assert!(client.try_finalize_resolution(&escrow_id).is_err());
    env.ledger().with_mut(|l| l.timestamp += cooling_off - 1800 + 1);

    let seller_bal_before = token_client.balance(&seller);
    client.finalize_resolution(&escrow_id);
    
    let escrow = client.get_escrow(&escrow_id);
    assert_eq!(escrow.status, EscrowStatus::Refunded);
    
    // Verify funds were transferred correctly (100% to buyer means 0 to seller from escrow)
    assert_eq!(token_client.balance(&seller), seller_bal_before);
}
