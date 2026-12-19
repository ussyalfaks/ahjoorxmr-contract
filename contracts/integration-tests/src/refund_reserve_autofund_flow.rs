use soroban_sdk::{
    testutils::{Address as _, Events, Ledger, LedgerInfo},
    token, Address, Env, Map, Symbol, TryFromVal, Val,
};

use ahjoor_payments::{AhjoorPaymentsContract, AhjoorPaymentsContractClient, PaymentStatus};
use ahjoor_refund::{AhjoorRefundContract, AhjoorRefundContractClient};

/// Deploys ahjoor-payments and ahjoor-refund wired together. When
/// `configure_reserve_token` is false the refund contract has no reserve
/// token, so any settlement deposit into it must fail.
struct TestEnvironment<'a> {
    env: Env,
    payments: AhjoorPaymentsContractClient<'a>,
    refund: AhjoorRefundContractClient<'a>,
    token_client: token::Client<'a>,
    customer: Address,
    merchant: Address,
}

impl<'a> TestEnvironment<'a> {
    fn setup(configure_reserve_token: bool) -> Self {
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
        let customer = Address::generate(&env);
        let merchant = Address::generate(&env);

        let token_admin_addr = Address::generate(&env);
        let token_contract_id = env.register_stellar_asset_contract_v2(token_admin_addr);
        let token_client = token::Client::new(&env, &token_contract_id.address());
        let token_admin = token::StellarAssetClient::new(&env, &token_contract_id.address());
        token_admin.mint(&customer, &5_000);

        let payments_id = env.register(AhjoorPaymentsContract, ());
        let payments = AhjoorPaymentsContractClient::new(&env, &payments_id);
        payments.initialize(&admin, &admin, &0u32);

        let refund_id = env.register(AhjoorRefundContract, ());
        let refund = AhjoorRefundContractClient::new(&env, &refund_id);
        refund.initialize(&admin, &payments_id, &86_400u64, &None);
        if configure_reserve_token {
            // min_bps / alert_bps are irrelevant here; only the token matters.
            refund.set_reserve_config(&admin, &token_client.address, &500u32, &1_000u32);
        }

        // Wire payments -> refund so settlements can fund the reserve.
        payments.set_refund_contract(&admin, &refund_id);

        TestEnvironment {
            env,
            payments,
            refund,
            token_client,
            customer,
            merchant,
        }
    }

    /// Creates and completes a payment, which settles it inline.
    fn create_completed_payment(&self, amount: i128) -> u32 {
        let pid = self.payments.create_payment(
            &self.customer,
            &self.merchant,
            &amount,
            &self.token_client.address,
            &None,
            &None,
            &None,
        );
        self.payments.complete_payment(&pid);
        pid
    }

    fn balance(&self, who: &Address) -> i128 {
        self.token_client.balance(who)
    }

    /// Data map of the event `name` published by `contract` in the most
    /// recent top-level invocation, if any.
    fn find_event(&self, contract: &Address, name: &str) -> Option<Map<Symbol, Val>> {
        let topic = Symbol::new(&self.env, name);
        self.env.events().all().iter().find_map(|(addr, topics, data)| {
            let first = topics.get(0)?;
            let is_match = &addr == contract
                && Symbol::try_from_val(&self.env, &first).ok().as_ref() == Some(&topic);
            if is_match {
                Map::<Symbol, Val>::try_from_val(&self.env, &data).ok()
            } else {
                None
            }
        })
    }

    fn event_field<T: TryFromVal<Env, Val>>(&self, data: &Map<Symbol, Val>, field: &str) -> T {
        let raw = data
            .get(Symbol::new(&self.env, field))
            .unwrap_or_else(|| panic!("event field `{}` missing", field));
        T::try_from_val(&self.env, &raw)
            .unwrap_or_else(|_| panic!("event field `{}` has unexpected type", field))
    }
}

/// #1269: A merchant that opted in has its configured share of a settlement
/// deposited into the ahjoor-refund merchant reserve, and only the remainder
/// is paid out.
#[test]
fn test_opted_in_settlement_deposits_share_into_refund_reserve() {
    const PAYMENT: i128 = 1_000;
    const BPS: u32 = 1_000; // 10%
    const SHARE: i128 = PAYMENT * BPS as i128 / 10_000;

    let t = TestEnvironment::setup(true);
    let payments_addr = t.payments.address.clone();
    let refund_addr = t.refund.address.clone();

    assert_eq!(t.payments.get_reserve_contribution_bps(&t.merchant), 0);
    t.payments.set_reserve_contribution_bps(&t.merchant, &BPS);
    assert_eq!(t.payments.get_reserve_contribution_bps(&t.merchant), BPS);

    let pid = t.create_completed_payment(PAYMENT);

    // Settlement emitted the contribution from the payments contract.
    let contributed = t
        .find_event(&payments_addr, "reserve_contributed")
        .expect("payments contract should emit reserve_contributed");
    assert_eq!(t.event_field::<u32>(&contributed, "payment_id"), pid);
    assert_eq!(t.event_field::<Address>(&contributed, "merchant"), t.merchant);
    assert_eq!(t.event_field::<i128>(&contributed, "amount"), SHARE);
    assert!(t
        .find_event(&payments_addr, "reserve_contribution_failed")
        .is_none());

    // Tokens moved: share into the refund contract, remainder to the merchant.
    assert_eq!(t.balance(&refund_addr), SHARE);
    assert_eq!(t.balance(&payments_addr), 0);
    assert_eq!(t.balance(&t.merchant), PAYMENT - SHARE);

    // The refund contract credited the merchant's canonical reserve.
    let summary = t.refund.get_reserve_balance_summary(&t.merchant);
    assert_eq!(summary.merchant_reserve_balance, SHARE);
    assert_eq!(summary.total_reserve_balance, SHARE);

    // The payment itself settles normally.
    assert_eq!(
        t.payments.get_payment(&pid).status,
        PaymentStatus::Completed
    );
}

/// A merchant that never opted in settles exactly as before: nothing is
/// deposited into the refund reserve.
#[test]
fn test_settlement_without_opt_in_does_not_touch_refund_reserve() {
    const PAYMENT: i128 = 1_000;

    let t = TestEnvironment::setup(true);
    let payments_addr = t.payments.address.clone();
    let refund_addr = t.refund.address.clone();

    t.create_completed_payment(PAYMENT);

    assert!(t
        .find_event(&payments_addr, "reserve_contributed")
        .is_none());
    assert_eq!(t.balance(&refund_addr), 0);
    assert_eq!(t.balance(&t.merchant), PAYMENT);
    assert_eq!(t.refund.get_reserve_balance_summary(&t.merchant).total_reserve_balance, 0);
}

/// If the refund contract cannot accept the deposit, the settlement still
/// completes in full, a `reserve_contribution_failed` event is emitted, and
/// no tokens are stranded in the refund contract.
#[test]
fn test_failed_reserve_deposit_falls_back_to_normal_settlement() {
    const PAYMENT: i128 = 1_000;
    const BPS: u32 = 1_000;

    // No reserve token configured, so the refund contract rejects the credit.
    let t = TestEnvironment::setup(false);
    let payments_addr = t.payments.address.clone();
    let refund_addr = t.refund.address.clone();

    t.payments.set_reserve_contribution_bps(&t.merchant, &BPS);

    let pid = t.create_completed_payment(PAYMENT);

    let failed = t
        .find_event(&payments_addr, "reserve_contribution_failed")
        .expect("payments contract should emit reserve_contribution_failed");
    assert_eq!(t.event_field::<u32>(&failed, "payment_id"), pid);
    assert_eq!(t.event_field::<i128>(&failed, "amount"), 100);
    assert!(t
        .find_event(&payments_addr, "reserve_contributed")
        .is_none());

    // Normal settlement: the merchant receives the full net amount.
    assert_eq!(t.balance(&t.merchant), PAYMENT);
    assert_eq!(t.balance(&refund_addr), 0);
    assert_eq!(
        t.payments.get_payment(&pid).status,
        PaymentStatus::Completed
    );
}
