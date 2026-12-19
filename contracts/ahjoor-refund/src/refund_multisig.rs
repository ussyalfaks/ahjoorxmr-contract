//! #1284: M-of-N multisig approval for large refunds.
//!
//! A merchant can configure a policy: an `amount_threshold`, a set of
//! `approvers`, an approval `threshold`, and an `approval_window_seconds`.
//! A refund whose amount is above `amount_threshold` cannot be finalized by a
//! single merchant key or delegate. Each approver calls `approve_refund`; the
//! refund stays pending until `threshold` distinct approvers have approved.
//! Approvals collected in one round expire `approval_window_seconds` after the
//! round's first approval, and an expired round is discarded.
//!
//! Admin approvals are not gated by the policy. Setting or removing an
//! existing policy needs approval from the current policy's `threshold`
//! approvers in the same call, so one merchant key cannot lower the threshold
//! on its own.

use crate::{
    events, AhjoorRefundContract, AhjoorRefundContractArgs, AhjoorRefundContractClient,
    INSTANCE_BUMP_AMOUNT, INSTANCE_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT,
    PERSISTENT_LIFETIME_THRESHOLD,
};
use soroban_sdk::{contractimpl, contracttype, Address, Env, Vec};

/// Maximum number of approvers in a merchant's refund multisig policy.
pub const MAX_REFUND_APPROVERS: u32 = 10;

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RefundMultisigPolicy {
    /// Refunds with an amount strictly above this need M-of-N approval.
    pub amount_threshold: i128,
    pub approvers: Vec<Address>,
    /// Number of distinct approvals required (1..=approvers.len()).
    pub threshold: u32,
    /// Seconds an approval round stays open after its first approval.
    pub approval_window_seconds: u64,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RefundApprovalRound {
    pub approvers: Vec<Address>,
    /// Ledger timestamp at which the collected approvals expire.
    pub expires_at: u64,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RefundMultisigKey {
    Policy(Address),
    Round(u32),
}

fn load_policy(env: &Env, merchant: &Address) -> Option<RefundMultisigPolicy> {
    env.storage()
        .persistent()
        .get(&RefundMultisigKey::Policy(merchant.clone()))
}

fn save_policy(env: &Env, merchant: &Address, policy: &RefundMultisigPolicy) {
    let key = RefundMultisigKey::Policy(merchant.clone());
    env.storage().persistent().set(&key, policy);
    env.storage().persistent().extend_ttl(
        &key,
        PERSISTENT_LIFETIME_THRESHOLD,
        PERSISTENT_BUMP_AMOUNT,
    );
}

fn save_round(env: &Env, refund_id: u32, round: &RefundApprovalRound) {
    let key = RefundMultisigKey::Round(refund_id);
    env.storage().persistent().set(&key, round);
    env.storage().persistent().extend_ttl(
        &key,
        PERSISTENT_LIFETIME_THRESHOLD,
        PERSISTENT_BUMP_AMOUNT,
    );
}

/// The open approval round for a refund, or `None` if none was started or it expired.
fn open_round(env: &Env, refund_id: u32) -> Option<RefundApprovalRound> {
    let round: RefundApprovalRound = env
        .storage()
        .persistent()
        .get(&RefundMultisigKey::Round(refund_id))?;
    if env.ledger().timestamp() < round.expires_at {
        Some(round)
    } else {
        None
    }
}

fn validate_policy(
    approvers: &Vec<Address>,
    threshold: u32,
    amount_threshold: i128,
    approval_window_seconds: u64,
) {
    let n = approvers.len();
    if n == 0
        || n > MAX_REFUND_APPROVERS
        || threshold == 0
        || threshold > n
        || amount_threshold < 0
        || approval_window_seconds == 0
    {
        panic!("InvalidRefundMultisigPolicy");
    }
    for i in 0..n {
        let a = approvers.get(i).unwrap();
        for j in (i + 1)..n {
            if approvers.get(j).unwrap() == a {
                panic!("InvalidRefundMultisigPolicy");
            }
        }
    }
}

/// Requires `policy.threshold` distinct current approvers in `signers`, each
/// authorizing the call. `merchant` has already authorized, so it is not asked
/// twice.
fn require_policy_quorum(
    merchant: &Address,
    policy: &RefundMultisigPolicy,
    signers: &Vec<Address>,
) {
    let n = signers.len();
    for i in 0..n {
        let s = signers.get(i).unwrap();
        for j in (i + 1)..n {
            if signers.get(j).unwrap() == s {
                panic!("DuplicateRefundApprover");
            }
        }
        if !policy.approvers.contains(&s) {
            panic!("NotARefundApprover");
        }
        if s != *merchant {
            s.require_auth();
        }
    }
    if n < policy.threshold {
        panic!("InsufficientRefundApprovals");
    }
}

/// The merchant's policy if a refund of `amount` needs M-of-N approval.
pub(crate) fn policy_for_amount(
    env: &Env,
    merchant: &Address,
    amount: i128,
) -> Option<RefundMultisigPolicy> {
    load_policy(env, merchant).filter(|p| amount > p.amount_threshold)
}

/// Panics if a refund of `amount` needs M-of-N approval. Used by paths that
/// would finalize a refund without collecting approvals.
pub(crate) fn require_below_threshold(env: &Env, merchant: &Address, amount: i128) {
    if policy_for_amount(env, merchant, amount).is_some() {
        panic!("RequiresMultisigApproval");
    }
}

/// Records `approver`'s approval of refund `refund_id` under `policy`. Returns
/// `true` once `policy.threshold` distinct current approvers have approved in
/// the open round; the round is then cleared.
pub(crate) fn record_approval(
    env: &Env,
    policy: &RefundMultisigPolicy,
    refund_id: u32,
    approver: &Address,
) -> bool {
    if !policy.approvers.contains(approver) {
        panic!("NotARefundApprover");
    }
    let mut round = match open_round(env, refund_id) {
        Some(r) => r,
        None => RefundApprovalRound {
            approvers: Vec::new(env),
            expires_at: env
                .ledger()
                .timestamp()
                .saturating_add(policy.approval_window_seconds),
        },
    };
    if round.approvers.contains(approver) {
        panic!("RefundAlreadyApproved");
    }
    round.approvers.push_back(approver.clone());

    // Approvals from approvers removed by a later policy change don't count.
    let mut valid: u32 = 0;
    for a in round.approvers.iter() {
        if policy.approvers.contains(&a) {
            valid += 1;
        }
    }
    events::emit_refund_approval_recorded(env, refund_id, approver.clone(), valid);

    if valid >= policy.threshold {
        env.storage()
            .persistent()
            .remove(&RefundMultisigKey::Round(refund_id));
        true
    } else {
        save_round(env, refund_id, &round);
        false
    }
}

#[contractimpl]
impl AhjoorRefundContract {
    /// #1284: Set or replace the merchant's refund multisig policy.
    ///
    /// The first policy needs only the merchant's authorization. Replacing an
    /// existing policy also needs `threshold` distinct approvers of the
    /// *current* policy listed in `change_approvers` (each must authorize).
    pub fn set_refund_multisig_policy(
        env: Env,
        merchant: Address,
        amount_threshold: i128,
        approvers: Vec<Address>,
        threshold: u32,
        approval_window_seconds: u64,
        change_approvers: Vec<Address>,
    ) {
        Self::require_not_paused(&env);
        merchant.require_auth();
        validate_policy(&approvers, threshold, amount_threshold, approval_window_seconds);

        if let Some(current) = load_policy(&env, &merchant) {
            require_policy_quorum(&merchant, &current, &change_approvers);
        }

        let approver_count = approvers.len();
        save_policy(
            &env,
            &merchant,
            &RefundMultisigPolicy {
                amount_threshold,
                approvers,
                threshold,
                approval_window_seconds,
            },
        );
        events::emit_refund_multisig_policy_set(
            &env,
            merchant,
            amount_threshold,
            threshold,
            approver_count,
        );
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// #1284: Remove the merchant's refund multisig policy. Needs `threshold`
    /// distinct current approvers in `change_approvers`.
    pub fn remove_refund_multisig_policy(
        env: Env,
        merchant: Address,
        change_approvers: Vec<Address>,
    ) {
        Self::require_not_paused(&env);
        merchant.require_auth();
        let current = load_policy(&env, &merchant).expect("No refund multisig policy");
        require_policy_quorum(&merchant, &current, &change_approvers);

        env.storage()
            .persistent()
            .remove(&RefundMultisigKey::Policy(merchant.clone()));
        events::emit_refund_multisig_policy_removed(&env, merchant);
    }

    /// #1284: The merchant's refund multisig policy, if any.
    pub fn get_refund_multisig_policy(
        env: Env,
        merchant: Address,
    ) -> Option<RefundMultisigPolicy> {
        load_policy(&env, &merchant)
    }

    /// #1284: Approvers collected so far for a pending refund in its open
    /// round. `None` if no round is open (none started, completed or expired).
    pub fn get_refund_approvals(env: Env, refund_id: u32) -> Option<Vec<Address>> {
        open_round(&env, refund_id).map(|r| r.approvers)
    }
}
