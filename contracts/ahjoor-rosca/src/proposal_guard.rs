//! Proposal spam controls (#1295, #1296).
//!
//! * **Open-proposal limit** — the admin may cap how many proposals a single
//!   member can have open at once. A proposal stops counting as open once
//!   `execute_proposal` settles it: executed, rejected on votes, or expired
//!   (voting ended without reaching quorum). 0 (default) = unlimited.
//! * **Refundable deposit** — the admin may require a deposit, paid in the
//!   group's base token, to open a proposal. It is returned to the creator
//!   when the proposal reaches quorum (whether it then passes or fails) and
//!   forfeited to the group's reward pool otherwise. 0 (default) = no deposit.

use crate::errors::ExtError5;
use crate::{DataKey, PERSISTENT_BUMP_AMOUNT, PERSISTENT_LIFETIME_THRESHOLD};
use soroban_sdk::{contractevent, contracttype, panic_with_error, token, Address, Env};

#[contracttype]
#[derive(Clone)]
pub enum ProposalGuardKey {
    /// u32 — max open proposals per member; 0 = unlimited (instance).
    MaxOpenProposals,
    /// u32 — number of open proposals created by a member (persistent).
    OpenProposals(Address),
    /// i128 — deposit required to create a proposal; 0 = none (instance).
    DepositAmount,
    /// ProposalDeposit — deposit held for a pending proposal (persistent).
    Deposit(u32),
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProposalDeposit {
    pub depositor: Address,
    pub token: Address,
    pub amount: i128,
}

#[contractevent(topics = ["max_open_proposals_set"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MaxOpenProposalsSet {
    pub max_open: u32,
}

#[contractevent(topics = ["proposal_deposit_set"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProposalDepositSet {
    pub amount: i128,
}

#[contractevent(topics = ["proposal_deposit_refunded"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProposalDepositRefunded {
    #[topic]
    pub proposal_id: u32,
    pub depositor: Address,
    pub amount: i128,
}

#[contractevent(topics = ["proposal_deposit_forfeited"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProposalDepositForfeited {
    #[topic]
    pub proposal_id: u32,
    pub depositor: Address,
    pub amount: i128,
}

pub(crate) fn set_max_open(env: &Env, max_open: u32) {
    env.storage()
        .instance()
        .set(&ProposalGuardKey::MaxOpenProposals, &max_open);
    MaxOpenProposalsSet { max_open }.publish(env);
}

pub(crate) fn max_open(env: &Env) -> u32 {
    env.storage()
        .instance()
        .get(&ProposalGuardKey::MaxOpenProposals)
        .unwrap_or(0)
}

pub(crate) fn set_deposit_amount(env: &Env, amount: i128) {
    if amount < 0 {
        panic_with_error!(env, ExtError5::InvalidProposalDeposit);
    }
    env.storage()
        .instance()
        .set(&ProposalGuardKey::DepositAmount, &amount);
    ProposalDepositSet { amount }.publish(env);
}

pub(crate) fn deposit_amount(env: &Env) -> i128 {
    env.storage()
        .instance()
        .get(&ProposalGuardKey::DepositAmount)
        .unwrap_or(0)
}

pub(crate) fn open_count(env: &Env, member: &Address) -> u32 {
    env.storage()
        .persistent()
        .get(&ProposalGuardKey::OpenProposals(member.clone()))
        .unwrap_or(0)
}

fn set_open_count(env: &Env, member: &Address, count: u32) {
    let key = ProposalGuardKey::OpenProposals(member.clone());
    if count == 0 {
        env.storage().persistent().remove(&key);
    } else {
        env.storage().persistent().set(&key, &count);
        env.storage().persistent().extend_ttl(
            &key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
    }
}

pub(crate) fn get_deposit(env: &Env, proposal_id: u32) -> Option<ProposalDeposit> {
    env.storage()
        .persistent()
        .get(&ProposalGuardKey::Deposit(proposal_id))
}

/// Enforces the open-proposal limit and collects the deposit. The caller
/// must already hold `creator.require_auth()`.
pub(crate) fn on_create(env: &Env, creator: &Address, proposal_id: u32) {
    let open = open_count(env, creator);
    let max = max_open(env);
    if max > 0 && open >= max {
        panic_with_error!(env, ExtError5::TooManyOpenProposals);
    }
    set_open_count(env, creator, open + 1);

    let amount = deposit_amount(env);
    if amount > 0 {
        let token_addr: Address = env
            .storage()
            .instance()
            .get(&DataKey::Token)
            .expect("Not initialized");
        token::Client::new(env, &token_addr).transfer(
            creator,
            &env.current_contract_address(),
            &amount,
        );
        let key = ProposalGuardKey::Deposit(proposal_id);
        env.storage().persistent().set(
            &key,
            &ProposalDeposit {
                depositor: creator.clone(),
                token: token_addr,
                amount,
            },
        );
        env.storage().persistent().extend_ttl(
            &key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
    }
}

/// Called once when voting on a proposal is settled. Frees the creator's
/// open-proposal slot and refunds (`quorum_reached`) or forfeits the deposit.
pub(crate) fn on_settle(env: &Env, creator: &Address, proposal_id: u32, quorum_reached: bool) {
    let open = open_count(env, creator);
    set_open_count(env, creator, open.saturating_sub(1));

    let key = ProposalGuardKey::Deposit(proposal_id);
    let deposit: Option<ProposalDeposit> = env.storage().persistent().get(&key);
    let Some(deposit) = deposit else {
        return;
    };
    env.storage().persistent().remove(&key);

    if quorum_reached {
        token::Client::new(env, &deposit.token).transfer(
            &env.current_contract_address(),
            &deposit.depositor,
            &deposit.amount,
        );
        ProposalDepositRefunded {
            proposal_id,
            depositor: deposit.depositor,
            amount: deposit.amount,
        }
        .publish(env);
    } else {
        // Funds already sit in the contract; credit them to the group pool.
        let pool: i128 = env
            .storage()
            .instance()
            .get(&DataKey::RewardPool)
            .unwrap_or(0);
        env.storage()
            .instance()
            .set(&DataKey::RewardPool, &(pool + deposit.amount));
        ProposalDepositForfeited {
            proposal_id,
            depositor: deposit.depositor,
            amount: deposit.amount,
        }
        .publish(env);
    }
}
