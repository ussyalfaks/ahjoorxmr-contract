extern crate std;

use super::*;
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token::StellarAssetClient,
    vec, Env,
};

struct Setup {
    env: Env,
    treasury: TreasuryContractClient<'static>,
    admin: Address,
    token: Address,
}

fn setup() -> Setup {
    let env = Env::default();
    env.mock_all_auths();
    let admin = Address::generate(&env);
    let id = env.register(TreasuryContract, ());
    let treasury = TreasuryContractClient::new(&env, &id);
    treasury.initialize(&admin);
    let token = env
        .register_stellar_asset_contract_v2(Address::generate(&env))
        .address();
    Setup {
        env,
        treasury,
        admin,
        token,
    }
}

fn fund(s: &Setup, amount: i128) {
    // Simulates a contract paying its fee to the treasury address.
    StellarAssetClient::new(&s.env, &s.token).mint(&s.treasury.address, &amount);
}

fn share(recipient: &Address, bps: u32) -> Share {
    Share {
        recipient: recipient.clone(),
        bps,
    }
}

fn set_distribution_now(s: &Setup, shares: &Vec<Share>) {
    s.treasury.set_distribution_delay_ledgers(&s.admin, &0);
    s.treasury.set_distribution(&s.admin, shares);
    s.treasury.execute_distribution_change();
}

fn set_ledger(s: &Setup, sequence: u32) {
    s.env.ledger().with_mut(|l| l.sequence_number = sequence);
}

#[test]
fn distribute_splits_by_bps_and_drains() {
    let s = setup();
    let a = Address::generate(&s.env);
    let b = Address::generate(&s.env);
    let c = Address::generate(&s.env);
    let keeper = Address::generate(&s.env);
    set_distribution_now(
        &s,
        &vec![&s.env, share(&a, 5_000), share(&b, 3_000), share(&c, 2_000)],
    );
    fund(&s, 1_001);

    let paid = s.treasury.distribute(&s.token, &keeper);
    assert_eq!(paid, 1_001);

    let tok = token::Client::new(&s.env, &s.token);
    assert_eq!(tok.balance(&a), 500);
    assert_eq!(tok.balance(&b), 300);
    // Rounding dust goes to the last recipient.
    assert_eq!(tok.balance(&c), 201);
    assert_eq!(tok.balance(&s.treasury.address), 0);
}

#[test]
fn preview_matches_distribution() {
    let s = setup();
    let a = Address::generate(&s.env);
    let b = Address::generate(&s.env);
    set_distribution_now(&s, &vec![&s.env, share(&a, 7_000), share(&b, 3_000)]);
    fund(&s, 10);
    let p = s.treasury.preview_distribution(&s.token);
    assert_eq!(p, vec![&s.env, (a, 7), (b, 3)]);
}

#[test]
fn distribute_without_distribution_fails() {
    let s = setup();
    fund(&s, 100);
    let r = s
        .treasury
        .try_distribute(&s.token, &Address::generate(&s.env));
    assert_eq!(r, Err(Ok(TreasuryError::DistributionNotSet.into())));
}

#[test]
fn distribute_empty_balance_fails() {
    let s = setup();
    let a = Address::generate(&s.env);
    set_distribution_now(&s, &vec![&s.env, share(&a, 10_000)]);
    let r = s
        .treasury
        .try_distribute(&s.token, &Address::generate(&s.env));
    assert_eq!(r, Err(Ok(TreasuryError::NothingToDistribute.into())));
}

#[test]
fn set_distribution_validation() {
    let s = setup();
    let a = Address::generate(&s.env);
    let b = Address::generate(&s.env);
    let e = &s.env;
    let t = &s.treasury;
    assert_eq!(
        t.try_set_distribution(&s.admin, &vec![e]),
        Err(Ok(TreasuryError::InvalidRecipientCount.into()))
    );
    assert_eq!(
        t.try_set_distribution(&s.admin, &vec![e, share(&a, 9_999)]),
        Err(Ok(TreasuryError::InvalidBpsTotal.into()))
    );
    assert_eq!(
        t.try_set_distribution(&s.admin, &vec![e, share(&a, 10_000), share(&b, 0)]),
        Err(Ok(TreasuryError::ZeroShare.into()))
    );
    assert_eq!(
        t.try_set_distribution(&s.admin, &vec![e, share(&a, 5_000), share(&a, 5_000)]),
        Err(Ok(TreasuryError::DuplicateRecipient.into()))
    );
    assert_eq!(
        t.try_set_distribution(&s.admin, &vec![e, share(&t.address, 10_000)]),
        Err(Ok(TreasuryError::TreasuryAsRecipient.into()))
    );
}

#[test]
fn non_admin_cannot_set_distribution() {
    let s = setup();
    let a = Address::generate(&s.env);
    let r = s
        .treasury
        .try_set_distribution(&Address::generate(&s.env), &vec![&s.env, share(&a, 10_000)]);
    assert_eq!(r, Err(Ok(TreasuryError::Unauthorized.into())));
}

// ── #1306: distribution timelock ────────────────────────────────────────────

#[test]
fn distribution_change_is_timelocked() {
    let s = setup();
    let a = Address::generate(&s.env);
    let b = Address::generate(&s.env);
    set_ledger(&s, 100);
    s.treasury.set_distribution_delay_ledgers(&s.admin, &10);
    assert_eq!(s.treasury.get_distribution_delay_ledgers(), 10);

    let shares = vec![&s.env, share(&a, 10_000)];
    s.treasury.set_distribution(&s.admin, &shares);

    // Active distribution is unchanged while the proposal is pending.
    assert_eq!(s.treasury.get_distribution().len(), 0);
    let pending = s.treasury.get_pending_distribution().unwrap();
    assert_eq!(pending.shares, shares);
    assert_eq!(pending.effective_ledger, 110);

    assert_eq!(
        s.treasury.try_execute_distribution_change(),
        Err(Ok(TreasuryError::DistributionChangeNotReady.into()))
    );
    set_ledger(&s, 109);
    assert_eq!(
        s.treasury.try_execute_distribution_change(),
        Err(Ok(TreasuryError::DistributionChangeNotReady.into()))
    );

    set_ledger(&s, 110);
    s.treasury.execute_distribution_change();
    assert_eq!(
        s.treasury.get_distribution(),
        vec![&s.env, share(&a, 10_000)]
    );
    assert_eq!(s.treasury.get_pending_distribution(), None);
    assert_eq!(
        s.treasury.try_execute_distribution_change(),
        Err(Ok(TreasuryError::NoPendingDistribution.into()))
    );

    // A second proposal replaces the previous pending change.
    s.treasury
        .set_distribution(&s.admin, &vec![&s.env, share(&b, 10_000)]);
    s.treasury
        .set_distribution(&s.admin, &vec![&s.env, share(&a, 5_000), share(&b, 5_000)]);
    assert_eq!(
        s.treasury.get_pending_distribution().unwrap().shares,
        vec![&s.env, share(&a, 5_000), share(&b, 5_000)]
    );
}

#[test]
fn pending_distribution_can_be_cancelled() {
    let s = setup();
    let a = Address::generate(&s.env);
    s.treasury.set_distribution_delay_ledgers(&s.admin, &10);
    s.treasury
        .set_distribution(&s.admin, &vec![&s.env, share(&a, 10_000)]);
    assert!(s.treasury.get_pending_distribution().is_some());

    assert_eq!(
        s.treasury
            .try_cancel_distribution_change(&Address::generate(&s.env)),
        Err(Ok(TreasuryError::Unauthorized.into()))
    );

    s.treasury.cancel_distribution_change(&s.admin);
    assert_eq!(s.treasury.get_pending_distribution(), None);
    assert_eq!(s.treasury.get_distribution().len(), 0);
    assert_eq!(
        s.treasury.try_cancel_distribution_change(&s.admin),
        Err(Ok(TreasuryError::NoPendingDistribution.into()))
    );
}

#[test]
fn distribution_delay_defaults_and_requires_admin() {
    let s = setup();
    assert_eq!(
        s.treasury.get_distribution_delay_ledgers(),
        DEFAULT_DISTRIBUTION_DELAY_LEDGERS
    );
    let outsider = Address::generate(&s.env);
    assert_eq!(
        s.treasury.try_set_distribution_delay_ledgers(&outsider, &5),
        Err(Ok(TreasuryError::Unauthorized.into()))
    );
}

// ── #1307: keeper reward and minimum balance ────────────────────────────────

#[test]
fn keeper_reward_bps_is_bounded() {
    let s = setup();
    let outsider = Address::generate(&s.env);
    assert_eq!(
        s.treasury.try_set_keeper_reward_bps(&outsider, &10),
        Err(Ok(TreasuryError::Unauthorized.into()))
    );
    assert_eq!(s.treasury.get_keeper_reward_bps(), 0);
    s.treasury
        .set_keeper_reward_bps(&s.admin, &MAX_KEEPER_REWARD_BPS);
    assert_eq!(s.treasury.get_keeper_reward_bps(), MAX_KEEPER_REWARD_BPS);
    assert_eq!(
        s.treasury
            .try_set_keeper_reward_bps(&s.admin, &(MAX_KEEPER_REWARD_BPS + 1)),
        Err(Ok(TreasuryError::KeeperRewardBpsExceedsMaximum.into()))
    );
}

#[test]
fn keeper_reward_paid_to_caller_before_shares() {
    let s = setup();
    let a = Address::generate(&s.env);
    let b = Address::generate(&s.env);
    let c = Address::generate(&s.env);
    let keeper = Address::generate(&s.env);
    set_distribution_now(
        &s,
        &vec![&s.env, share(&a, 5_000), share(&b, 3_000), share(&c, 2_000)],
    );
    s.treasury.set_keeper_reward_bps(&s.admin, &500);
    fund(&s, 1_000);

    let paid = s.treasury.distribute(&s.token, &keeper);
    assert_eq!(paid, 1_000);

    let tok = token::Client::new(&s.env, &s.token);
    assert_eq!(tok.balance(&keeper), 50);
    assert_eq!(tok.balance(&a), 475);
    assert_eq!(tok.balance(&b), 285);
    assert_eq!(tok.balance(&c), 190);
    assert_eq!(tok.balance(&s.treasury.address), 0);
}

#[test]
fn distribute_is_noop_below_minimum_balance() {
    let s = setup();
    let a = Address::generate(&s.env);
    let keeper = Address::generate(&s.env);
    set_distribution_now(&s, &vec![&s.env, share(&a, 10_000)]);
    s.treasury.set_min_distribution_balance(&s.admin, &1_000);
    assert_eq!(s.treasury.get_min_distribution_balance(), 1_000);

    assert_eq!(
        s.treasury
            .try_set_min_distribution_balance(&s.admin, &(-1i128)),
        Err(Ok(TreasuryError::InvalidMinimumBalance.into()))
    );

    fund(&s, 999);
    assert_eq!(s.treasury.distribute(&s.token, &keeper), 0);
    let tok = token::Client::new(&s.env, &s.token);
    assert_eq!(tok.balance(&a), 0);
    assert_eq!(tok.balance(&s.treasury.address), 999);
    assert_eq!(
        s.treasury
            .get_distribution_history(&s.token, &0u32, &10u32)
            .len(),
        0
    );

    fund(&s, 1);
    assert_eq!(s.treasury.distribute(&s.token, &keeper), 1_000);
    assert_eq!(tok.balance(&a), 1_000);
}

// ── #1308: distribution history ─────────────────────────────────────────────

#[test]
fn distribution_history_records_and_paginates() {
    let s = setup();
    let a = Address::generate(&s.env);
    let keeper = Address::generate(&s.env);
    set_distribution_now(&s, &vec![&s.env, share(&a, 10_000)]);

    for (i, amount) in [100i128, 200, 300].iter().enumerate() {
        set_ledger(&s, 10 + i as u32 * 10);
        fund(&s, *amount);
        s.treasury.distribute(&s.token, &keeper);
    }

    let all = s.treasury.get_distribution_history(&s.token, &0u32, &10u32);
    assert_eq!(all.len(), 3);
    for i in 0..3u32 {
        let entry = all.get(i).unwrap();
        assert_eq!(entry.token, s.token);
        assert_eq!(entry.total, [100i128, 200, 300][i as usize]);
        assert_eq!(entry.ledger, 10 + i * 10);
    }

    let page = s.treasury.get_distribution_history(&s.token, &1u32, &1u32);
    assert_eq!(page.len(), 1);
    assert_eq!(page.get(0).unwrap().total, 200);

    let past_end = s.treasury.get_distribution_history(&s.token, &3u32, &10u32);
    assert_eq!(past_end.len(), 0);
    let zero_limit = s.treasury.get_distribution_history(&s.token, &0u32, &0u32);
    assert_eq!(zero_limit.len(), 0);

    let other_token = s
        .env
        .register_stellar_asset_contract_v2(Address::generate(&s.env))
        .address();
    assert_eq!(
        s.treasury
            .get_distribution_history(&other_token, &0u32, &10u32)
            .len(),
        0
    );
}

#[test]
fn admin_rotation() {
    let s = setup();
    let new_admin = Address::generate(&s.env);
    assert_eq!(
        s.treasury.try_accept_admin(&new_admin),
        Err(Ok(TreasuryError::Unauthorized.into()))
    );
    s.treasury.propose_admin(&s.admin, &new_admin);
    s.treasury.accept_admin(&new_admin);
    assert_eq!(s.treasury.get_admin(), new_admin);
}

#[test]
fn double_initialize_fails() {
    let s = setup();
    assert_eq!(
        s.treasury.try_initialize(&s.admin),
        Err(Ok(TreasuryError::AlreadyInitialized.into()))
    );
}

// ── per-token distribution overrides ─────────────────────────────────────────

#[test]
fn token_override_used_by_distribute_and_preview() {
    let s = setup();
    let a = Address::generate(&s.env);
    let b = Address::generate(&s.env);
    set_distribution_now(&s, &vec![&s.env, share(&a, 5_000), share(&b, 5_000)]);
    s.treasury.set_token_distribution(
        &s.admin,
        &s.token,
        &vec![&s.env, share(&a, 2_000), share(&b, 8_000)],
    );
    fund(&s, 1_000);

    let preview = s.treasury.preview_distribution(&s.token);
    assert_eq!(
        preview,
        vec![&s.env, (a.clone(), 200i128), (b.clone(), 800i128)]
    );

    assert_eq!(s.treasury.distribute(&s.token, &Address::generate(&s.env)), 1_000);
    let tok = token::Client::new(&s.env, &s.token);
    assert_eq!(tok.balance(&a), 200);
    assert_eq!(tok.balance(&b), 800);
}

#[test]
fn other_tokens_keep_default_distribution() {
    let s = setup();
    let a = Address::generate(&s.env);
    let b = Address::generate(&s.env);
    let other = s
        .env
        .register_stellar_asset_contract_v2(Address::generate(&s.env))
        .address();
    set_distribution_now(&s, &vec![&s.env, share(&a, 5_000), share(&b, 5_000)]);
    s.treasury
        .set_token_distribution(&s.admin, &other, &vec![&s.env, share(&a, 10_000)]);
    fund(&s, 1_000);

    s.treasury.distribute(&s.token, &Address::generate(&s.env));
    let tok = token::Client::new(&s.env, &s.token);
    assert_eq!(tok.balance(&a), 500);
    assert_eq!(tok.balance(&b), 500);
    assert_eq!(s.treasury.get_token_distribution(&s.token), None);
    assert_eq!(s.treasury.get_effective_distribution(&other).len(), 1);
}

#[test]
fn token_override_works_without_default() {
    let s = setup();
    let a = Address::generate(&s.env);
    s.treasury
        .set_token_distribution(&s.admin, &s.token, &vec![&s.env, share(&a, 10_000)]);
    fund(&s, 750);
    assert_eq!(s.treasury.distribute(&s.token, &Address::generate(&s.env)), 750);
    assert_eq!(token::Client::new(&s.env, &s.token).balance(&a), 750);
}

#[test]
fn clearing_override_falls_back_to_default() {
    let s = setup();
    let a = Address::generate(&s.env);
    let b = Address::generate(&s.env);
    set_distribution_now(&s, &vec![&s.env, share(&a, 5_000), share(&b, 5_000)]);
    s.treasury
        .set_token_distribution(&s.admin, &s.token, &vec![&s.env, share(&a, 10_000)]);
    s.treasury.clear_token_distribution(&s.admin, &s.token);
    fund(&s, 100);
    let preview = s.treasury.preview_distribution(&s.token);
    assert_eq!(
        preview,
        vec![&s.env, (a.clone(), 50i128), (b.clone(), 50i128)]
    );
}

#[test]
fn token_override_validates_shares() {
    let s = setup();
    let a = Address::generate(&s.env);
    let res =
        s.treasury
            .try_set_token_distribution(&s.admin, &s.token, &vec![&s.env, share(&a, 9_000)]);
    assert_eq!(res, Err(Ok(TreasuryError::InvalidBpsTotal.into())));
}

#[test]
fn token_override_requires_admin() {
    let s = setup();
    let a = Address::generate(&s.env);
    let stranger = Address::generate(&s.env);
    let res = s.treasury.try_set_token_distribution(
        &stranger,
        &s.token,
        &vec![&s.env, share(&a, 10_000)],
    );
    assert_eq!(res, Err(Ok(TreasuryError::Unauthorized.into())));
}
