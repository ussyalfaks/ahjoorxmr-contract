//! Proposal cancellation (#1290).
//!
//! A proposal's creator, or the group admin, can withdraw a `Pending`
//! proposal before its voting window ends:
//!
//! * at any time while no vote has been cast on it, or
//! * once votes exist, only within the admin-configured cancellation cutoff:
//!   `cancel_cutoff_secs` after the proposal was created. 0 (the default)
//!   means proposals with votes can never be cancelled.
//!
//! A cancelled proposal is marked `ProposalStatus::Cancelled` and can no
//! longer be voted on or executed. Like any other settled proposal it frees
//! the creator's open-proposal slot. Its deposit, if any, is refunded when
//! the creator cancels and forfeited to the reward pool when the admin
//! cancels someone else's proposal, so the deposit keeps deterring spam.

use crate::errors::{Error, ExtError5};
use crate::{
    proposal_guard, DataKey, DataKey2, DataKey3, DataKey5, Proposal, ProposalStatus, ProposalType,
    INSTANCE_BUMP_AMOUNT, INSTANCE_LIFETIME_THRESHOLD,
};
use soroban_sdk::{contractevent, contracttype, panic_with_error, Address, BytesN, Env, Map};

#[contracttype]
#[derive(Clone)]
pub enum ProposalCancelKey {
    /// u64 — seconds after creation during which a proposal with votes can
    /// still be cancelled; 0 = never (instance).
    ProposalCancelCutoff,
}

#[contractevent(topics = ["proposal_cancel_cutoff_set"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProposalCancelCutoffSet {
    pub cutoff_secs: u64,
}

#[contractevent(topics = ["proposal_cancelled"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProposalCancelled {
    #[topic]
    pub proposal_id: u32,
    pub cancelled_by: Address,
    pub creator: Address,
    /// Whether any vote had been cast before cancellation.
    pub had_votes: bool,
}

pub(crate) fn set_cutoff(env: &Env, cutoff_secs: u64) {
    env.storage()
        .instance()
        .set(&ProposalCancelKey::ProposalCancelCutoff, &cutoff_secs);
    ProposalCancelCutoffSet { cutoff_secs }.publish(env);
}

pub(crate) fn cutoff(env: &Env) -> u64 {
    env.storage()
        .instance()
        .get(&ProposalCancelKey::ProposalCancelCutoff)
        .unwrap_or(0)
}

/// Cancels `proposal_id` on behalf of `caller`, who must already hold
/// `caller.require_auth()`.
pub(crate) fn cancel(env: &Env, caller: &Address, proposal_id: u32) {
    let mut proposals: Map<u32, Proposal> = env
        .storage()
        .instance()
        .get(&DataKey::Proposals)
        .unwrap_or(Map::new(env));
    let mut proposal = proposals
        .get(proposal_id)
        .unwrap_or_else(|| panic_with_error!(env, Error::ProposalNotFound));

    if proposal.status != ProposalStatus::Pending {
        panic_with_error!(env, Error::ProposalNotPending);
    }

    let admin: Address = env
        .storage()
        .instance()
        .get(&DataKey::Admin)
        .expect("Not initialized");
    let by_creator = *caller == proposal.creator;
    if !by_creator && *caller != admin {
        panic_with_error!(env, ExtError5::NotProposalCreatorOrAdmin);
    }

    // Once voting has ended the outcome belongs to `execute_proposal`.
    let now = env.ledger().timestamp();
    if now > proposal.deadline {
        panic_with_error!(env, Error::VotingDeadlinePassed);
    }

    let had_votes = has_votes(env, &proposal);
    if had_votes {
        let cutoff = cutoff(env);
        if cutoff == 0 || now >= proposal.created_at.saturating_add(cutoff) {
            panic_with_error!(env, ExtError5::ProposalCancelWindowClosed);
        }
    }

    proposal.status = ProposalStatus::Cancelled;
    proposals.set(proposal_id, proposal.clone());
    env.storage()
        .instance()
        .set(&DataKey::Proposals, &proposals);

    release_side_state(env, &proposal);
    proposal_guard::on_settle(env, &proposal.creator, proposal_id, by_creator);

    ProposalCancelled {
        proposal_id,
        cancelled_by: caller.clone(),
        creator: proposal.creator,
        had_votes,
    }
    .publish(env);

    env.storage()
        .instance()
        .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
}

/// True if any vote, direct, delegated or by proxy, was recorded.
fn has_votes(env: &Env, proposal: &Proposal) -> bool {
    if proposal.votes_for != 0 || proposal.votes_against != 0 {
        return true;
    }
    let proposal_votes: Map<u32, Map<Address, bool>> = env
        .storage()
        .instance()
        .get(&DataKey::ProposalVotes)
        .unwrap_or(Map::new(env));
    proposal_votes
        .get(proposal.id)
        .map(|votes| !votes.is_empty())
        .unwrap_or(false)
}

/// Clears per-type state that would otherwise keep the cancelled proposal
/// "active" for its flow.
fn release_side_state(env: &Env, proposal: &Proposal) {
    match proposal.proposal_type {
        ProposalType::Reinstatement => {
            // Let the suspended member file a new reinstatement request.
            let mut active: Map<Address, u32> = env
                .storage()
                .instance()
                .get(&DataKey2::ActiveReinstatementProposal)
                .unwrap_or(Map::new(env));
            if active.get(proposal.target_member.clone()) == Some(proposal.id) {
                active.remove(proposal.target_member.clone());
                env.storage()
                    .instance()
                    .set(&DataKey2::ActiveReinstatementProposal, &active);
            }
        }
        ProposalType::MemberFreeze => {
            let mut reasons: Map<u32, BytesN<32>> = env
                .storage()
                .instance()
                .get(&DataKey3::MemberFreezeReasons)
                .unwrap_or(Map::new(env));
            if reasons.contains_key(proposal.id) {
                reasons.remove(proposal.id);
                env.storage()
                    .instance()
                    .set(&DataKey3::MemberFreezeReasons, &reasons);
            }
        }
        // Drop the value the proposal would have applied.
        ProposalType::CharterUpdate => {
            env.storage()
                .persistent()
                .remove(&DataKey5::PendingCharter(proposal.id));
        }
        ProposalType::PayoutVestingUpdate => {
            env.storage()
                .persistent()
                .remove(&DataKey5::PendingVestingLedgers(proposal.id));
        }
        _ => {}
    }
}
