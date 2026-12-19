use soroban_sdk::{testutils::Address as _, token, vec, Address, Env};

use ahjoor_payments::{AhjoorPaymentsContract, AhjoorPaymentsContractClient};
use ahjoor_treasury::{Share, TreasuryContract, TreasuryContractClient};

const AMOUNT: i128 = 1_000;
const FEE_BPS: u32 = 100; // 1% => 10 per payment
const FEE: i128 = AMOUNT * FEE_BPS as i128 / 10_000;

struct TestEnvironment<'a> {
    env: Env,
    payments: AhjoorPaymentsContractClient<'a>,
    treasury: TreasuryContractClient<'a>,
    token_client: token::Client<'a>,
    admin: Address,
    fee_recipient: Address,
    customer: Address,
    merchant: Address,
}

impl<'a> TestEnvironment<'a> {
    fn setup() -> Self {
        let env = Env::default();
        env.mock_all_auths();

        let admin = Address::generate(&env);
        let fee_recipient = Address::generate(&env);
        let customer = Address::generate(&env);
        let merchant = Address::generate(&env);

        let token_contract = env.register_stellar_asset_contract_v2(Address::generate(&env));
        let token_client = token::Client::new(&env, &token_contract.address());
        token::StellarAssetClient::new(&env, &token_contract.address())
            .mint(&customer, &(AMOUNT * 10));

        let payments_id = env.register(AhjoorPaymentsContract, ());
        let payments = AhjoorPaymentsContractClient::new(&env, &payments_id);
        payments.initialize(&admin, &fee_recipient, &0u32);
        payments.update_fee(&admin, &FEE_BPS);

        let treasury_id = env.register(TreasuryContract, ());
        let treasury = TreasuryContractClient::new(&env, &treasury_id);
        treasury.initialize(&admin);

        TestEnvironment {
            env,
            payments,
            treasury,
            token_client,
            admin,
            fee_recipient,
            customer,
            merchant,
        }
    }

    fn pay_and_complete(&self) {
        let pid = self.payments.create_payment(
            &self.customer,
            &self.merchant,
            &AMOUNT,
            &self.token_client.address,
            &None,
            &None,
            &None,
        );
        self.payments.complete_payment(&pid);
    }
}

#[test]
fn test_fees_route_to_treasury_when_set_and_treasury_distributes_them() {
    let t = TestEnvironment::setup();
    let beneficiary = Address::generate(&t.env);

    t.payments.update_treasury(&t.admin, &Some(t.treasury.address.clone()));
    assert_eq!(t.payments.get_treasury(), Some(t.treasury.address.clone()));

    t.pay_and_complete();

    assert_eq!(t.token_client.balance(&t.treasury.address), FEE);
    assert_eq!(t.token_client.balance(&t.fee_recipient), 0);
    assert_eq!(t.token_client.balance(&t.merchant), AMOUNT - FEE);

    // The treasury's own split then pays the collected fees out.
    t.treasury.set_distribution(
        &t.admin,
        &vec![
            &t.env,
            Share {
                recipient: beneficiary.clone(),
                bps: 10_000,
            },
        ],
    );
    let paid = t.treasury.distribute(&t.token_client.address);
    assert_eq!(paid, FEE);
    assert_eq!(t.token_client.balance(&beneficiary), FEE);
    assert_eq!(t.token_client.balance(&t.treasury.address), 0);
}

#[test]
fn test_fees_go_to_fee_recipient_when_treasury_unset() {
    let t = TestEnvironment::setup();

    assert_eq!(t.payments.get_treasury(), None);

    t.pay_and_complete();

    assert_eq!(t.token_client.balance(&t.fee_recipient), FEE);
    assert_eq!(t.token_client.balance(&t.treasury.address), 0);
    assert_eq!(t.token_client.balance(&t.merchant), AMOUNT - FEE);
}

#[test]
fn test_clearing_treasury_restores_fee_recipient_routing() {
    let t = TestEnvironment::setup();

    t.payments.update_treasury(&t.admin, &Some(t.treasury.address.clone()));
    t.payments.update_treasury(&t.admin, &None);
    assert_eq!(t.payments.get_treasury(), None);

    t.pay_and_complete();

    assert_eq!(t.token_client.balance(&t.fee_recipient), FEE);
    assert_eq!(t.token_client.balance(&t.treasury.address), 0);
}
