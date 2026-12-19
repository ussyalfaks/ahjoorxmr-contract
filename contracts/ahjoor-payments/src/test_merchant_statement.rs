#![cfg(test)]
//! #1267: period statements (`get_merchant_statement`) built from settlement
//! batches, checked against the token balances they must reconcile with.
use super::*;
use soroban_sdk::token::Client as TokenClient;
use soroban_sdk::token::StellarAssetClient as TokenAdminClient;
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    vec, Address, Env, String,
};

const FEE_BPS: u32 = 100; // 1%

struct Setup<'a> {
    env: Env,
    client: AhjoorPaymentsContractClient<'a>,
    admin: Address,
    fee_recipient: Address,
    token: Address,
    token_client: TokenClient<'a>,
    customer: Address,
    merchant: Address,
}

fn setup<'a>() -> Setup<'a> {
    let env = Env::default();
    env.mock_all_auths();

    let contract_id = env.register(AhjoorPaymentsContract, ());
    let client = AhjoorPaymentsContractClient::new(&env, &contract_id);
    let admin = Address::generate(&env);
    let fee_recipient = Address::generate(&env);
    let token = env
        .register_stellar_asset_contract_v2(admin.clone())
        .address();
    let token_client = TokenClient::new(&env, &token);
    let token_admin = TokenAdminClient::new(&env, &token);

    client.initialize(&admin, &fee_recipient, &FEE_BPS);

    let customer = Address::generate(&env);
    let merchant = Address::generate(&env);
    token_admin.mint(&customer, &1_000_000);

    Setup {
        env,
        client,
        admin,
        fee_recipient,
        token,
        token_client,
        customer,
        merchant,
    }
}

impl<'a> Setup<'a> {
    /// A payment released to `merchant` through dispute resolution is
    /// completed but unsettled, so it is eligible for batch settlement.
    fn settleable_payment(&self, amount: i128) -> u32 {
        let id = self.client.create_payment(
            &self.customer,
            &self.merchant,
            &amount,
            &self.token,
            &None,
            &None,
            &None,
        );
        self.client
            .dispute_payment(&self.customer, &id, &String::from_str(&self.env, "late"));
        self.client.resolve_dispute(&id, &true);
        id
    }

    /// Settles one payment at `ledger` and returns nothing; the batch is the
    /// merchant's next entry in the settlement index.
    fn settle_at(&self, ledger: u32, amount: i128) {
        self.env
            .ledger()
            .with_mut(|l| l.sequence_number = ledger);
        let id = self.settleable_payment(amount);
        self.client
            .settle_merchant_payments(&self.admin, &self.merchant, &vec![&self.env, id]);
    }

    fn statement(&self, from: u32, to: u32) -> MerchantStatement {
        self.client
            .get_merchant_statement(&self.merchant, &self.token, &from, &to)
    }
}

#[test]
fn test_statement_reconciles_with_token_transfers() {
    let s = setup();
    s.env.ledger().with_mut(|l| l.sequence_number = 500);
    let p1 = s.settleable_payment(1_000);
    let p2 = s.settleable_payment(2_000);
    s.client
        .settle_merchant_payments(&s.admin, &s.merchant, &vec![&s.env, p1, p2]);

    let st = s.statement(500, 500);
    assert_eq!(
        st,
        MerchantStatement {
            payments_received: 3_000,
            fees: 30,
            withdrawals: 2_970,
            reserve_held: 0,
            batch_count: 1,
        }
    );
    assert_eq!(st.withdrawals, s.token_client.balance(&s.merchant));
    assert_eq!(st.fees, s.token_client.balance(&s.fee_recipient));
}

#[test]
fn test_statement_reconciles_with_rolling_reserve() {
    let s = setup();
    s.client.set_rolling_reserve(&s.merchant, &1_000, &100); // 10%
    s.env.ledger().with_mut(|l| l.sequence_number = 700);
    let id = s.settleable_payment(1_000);
    s.client
        .settle_merchant_payments(&s.admin, &s.merchant, &vec![&s.env, id]);

    let st = s.statement(0, 1_000);
    assert_eq!(st.payments_received, 1_000);
    assert_eq!(st.fees, 10);
    assert_eq!(st.reserve_held, 99);
    assert_eq!(st.withdrawals, 891);
    assert_eq!(st.withdrawals, s.token_client.balance(&s.merchant));
    assert_eq!(
        st.payments_received - st.fees - st.withdrawals,
        st.reserve_held
    );
}

#[test]
fn test_statement_range_is_inclusive_and_filters_by_ledger() {
    let s = setup();
    s.settle_at(100, 100);
    s.settle_at(200, 200);
    s.settle_at(300, 400);

    // Both bounds are inclusive.
    let first = s.statement(100, 100);
    assert_eq!((first.payments_received, first.batch_count), (100, 1));

    let middle = s.statement(150, 250);
    assert_eq!((middle.payments_received, middle.batch_count), (200, 1));

    let edges = s.statement(200, 300);
    assert_eq!((edges.payments_received, edges.batch_count), (600, 2));

    let all = s.statement(0, 1_000);
    assert_eq!((all.payments_received, all.batch_count), (700, 3));

    // Gaps and ranges before the first batch are empty.
    assert_eq!(s.statement(201, 299).batch_count, 0);
    assert_eq!(s.statement(0, 99).batch_count, 0);
}

#[test]
fn test_split_windows_sum_to_token_balance() {
    let s = setup();
    s.client.set_rolling_reserve(&s.merchant, &1_000, &100); // 10%
    s.settle_at(100, 1_000);
    s.settle_at(200, 2_000);
    s.settle_at(300, 3_000);

    let early = s.statement(0, 199);
    let late = s.statement(200, 1_000);
    let whole = s.statement(0, 1_000);

    assert_eq!(early.payments_received + late.payments_received, whole.payments_received);
    assert_eq!(early.fees + late.fees, whole.fees);
    assert_eq!(early.withdrawals + late.withdrawals, whole.withdrawals);
    assert_eq!(early.batch_count + late.batch_count, whole.batch_count);
    assert_eq!(whole.withdrawals, s.token_client.balance(&s.merchant));
    assert_eq!(whole.fees, s.token_client.balance(&s.fee_recipient));
}

#[test]
fn test_statement_ignores_other_tokens() {
    let s = setup();
    s.settle_at(100, 500);

    let other = s
        .env
        .register_stellar_asset_contract_v2(s.admin.clone())
        .address();
    let st = s
        .client
        .get_merchant_statement(&s.merchant, &other, &0, &1_000);
    assert_eq!(
        st,
        MerchantStatement {
            payments_received: 0,
            fees: 0,
            withdrawals: 0,
            reserve_held: 0,
            batch_count: 0,
        }
    );
}

#[test]
fn test_statement_empty_for_merchant_without_batches() {
    let s = setup();
    let stranger = Address::generate(&s.env);
    let st = s
        .client
        .get_merchant_statement(&stranger, &s.token, &0, &1_000);
    assert_eq!(st.batch_count, 0);
    assert_eq!(st.payments_received, 0);
}

#[test]
#[should_panic(expected = "InvalidLedgerRange")]
fn test_statement_rejects_inverted_range() {
    let s = setup();
    s.statement(200, 100);
}

#[test]
#[should_panic(expected = "LedgerRangeTooLarge")]
fn test_statement_rejects_window_over_max() {
    let s = setup();
    s.statement(0, MAX_STATEMENT_WINDOW_LEDGERS + 1);
}

#[test]
fn test_statement_accepts_window_at_max() {
    let s = setup();
    assert_eq!(
        s.statement(0, MAX_STATEMENT_WINDOW_LEDGERS).batch_count,
        0
    );
}
