use soroban_sdk::{contractevent, Address, BytesN, Env, String, Symbol, Vec};

/// Event: Refund reason code recorded (#157)
#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundReasonRecorded {
    pub refund_id: u32,
    pub reason_code: u32,
}

/// Event: Refund auto-rejected after idle window (#158)
#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundAutoRejected {
    pub refund_id: u32,
    pub elapsed_seconds: u64,
}

/// Event: Customer appealed a rejected refund (#159)
#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundAppealed {
    pub refund_id: u32,
    pub customer: Address,
}

/// Event: Admin resolved a refund appeal (#159)
#[contractevent]
#[derive(Clone, Debug)]
pub struct AppealResolved {
    pub refund_id: u32,
    pub approved: bool,
}

/// Event: Refund requested
#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundRequested {
    pub refund_id: u32,
    pub customer: Address,
    pub amount: i128,
    pub token: Address,
    pub reason: String,
}

/// Event: Refund approved
#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundApproved {
    pub refund_id: u32,
    pub approved_by: Address,
    pub approved_at: u64,
    /// Restocking fee deducted from the refund (0 = none).
    pub restocking_fee: i128,
}

/// Event: Refund rejected
#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundRejected {
    pub refund_id: u32,
    pub rejected_by: Address,
    pub rejection_reason: String,
    pub rejected_at: u64,
}

/// Event: Refund processed (tokens transferred)
#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundProcessed {
    pub refund_id: u32,
    pub customer: Address,
    pub amount: i128,
    pub processed_at: u64,
}

/// Event: Contract WASM upgraded
#[contractevent]
#[derive(Clone, Debug)]
pub struct ContractUpgraded {
    pub old_version: u32,
    pub new_version: u32,
    pub by_admin: Address,
}

/// Event: Contract paused
#[contractevent]
#[derive(Clone, Debug)]
pub struct ContractPaused {
    pub admin: Address,
    pub reason: String,
    pub timestamp: u64,
}

/// Event: Contract resumed
#[contractevent]
#[derive(Clone, Debug)]
pub struct ContractResumed {
    pub admin: Address,
    pub timestamp: u64,
}

/// Event: Merchant made a counter-offer on a refund request
#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundCounterOffered {
    pub refund_id: u32,
    pub merchant: Address,
    pub counter_amount: i128,
    pub expires_at: u64,
}

/// Event: Customer accepted the counter-offer
#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundCounterAccepted {
    pub refund_id: u32,
    pub customer: Address,
    pub amount: i128,
}

/// Event: Customer rejected the counter-offer (escalated to admin)
#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundCounterRejected {
    pub refund_id: u32,
    pub customer: Address,
}

/// Event: Counter-offer expired and auto-settled
#[contractevent]
#[derive(Clone, Debug)]
pub struct CounterOfferExpired {
    pub refund_id: u32,
    /// true = original refund accepted, false = rejected
    pub resolution: bool,
    pub original_amount: i128,
}

/// Event: Refund auto-approved after dispute window elapsed without merchant response
#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundAutoApproved {
    pub refund_id: u32,
    pub customer: Address,
    pub amount: i128,
}

/// Event: Refund auto-approved via whitelist
#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundAutoApprovedWhitelist {
    pub refund_id: u32,
    pub merchant: Address,
    pub amount: i128,
}

/// Event: Escrow refund registered
#[contractevent]
#[derive(Clone, Debug)]
pub struct EscrowRefundRegistered {
    pub refund_id: u32,
    pub escrow_id: u32,
    pub buyer: Address,
    pub amount: i128,
}

/// Event: Refund fee collected
#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundFeeCollected {
    pub refund_id: u32,
    pub fee_amount: i128,
}

/// Event: Partial refund cap threshold reached
#[contractevent]
#[derive(Clone, Debug)]
pub struct PartialRefundCapApplied {
    pub refund_id: u32,
    pub remaining_refundable: i128,
}

/// Event: Tier applied to a refund request
#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundTierApplied {
    pub refund_id: u32,
    pub tier_bps: u32,
    pub max_refundable: i128,
}

/// Event: Merchant initiated immediate refund
#[contractevent]
#[derive(Clone, Debug)]
pub struct MerchantInitiatedRefund {
    pub refund_id: u32,
    pub payment_id: u32,
    pub merchant: Address,
    pub amount: i128,
    pub reason_code: u32,
}

/// Event: Bulk approved refunds processed
#[contractevent]
#[derive(Clone, Debug)]
pub struct BulkRefundProcessed {
    pub count: u32,
    pub total_amount: i128,
}

// --- Issue #166: Per-Customer Refund Request Cooldown Period ---

/// Event: Customer attempted a refund request within the cooldown window
#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundCooldownActive {
    pub customer: Address,
    pub next_eligible_at: u64,
}

// --- Issue #167: Delegated Refund Approval for Merchant Sub-Admins ---

/// Event: A delegate was added for a merchant
#[contractevent]
#[derive(Clone, Debug)]
pub struct DelegateAdded {
    pub merchant: Address,
    pub delegate: Address,
}

/// Event: A refund was approved by a merchant delegate
#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundApprovedByDelegate {
    pub refund_id: u32,
    pub delegate: Address,
}

// --- Issue #168: Refund Request Expiry with Auto-Cancellation ---

/// Event: A refund request was cancelled (by customer or auto-cancelled)
#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundRequestCancelled {
    pub refund_id: u32,
    pub cancelled_by: Address,
}

// --- Helper Emission Functions ---

pub fn emit_refund_requested(
    e: &Env,
    refund_id: u32,
    customer: Address,
    amount: i128,
    token: Address,
    reason: String,
) {
    RefundRequested {
        refund_id,
        customer,
        amount,
        token,
        reason,
    }
    .publish(e);
}

pub fn emit_refund_approved(
    e: &Env,
    refund_id: u32,
    approved_by: Address,
    approved_at: u64,
    restocking_fee: i128,
) {
    RefundApproved {
        refund_id,
        approved_by,
        approved_at,
        restocking_fee,
    }
    .publish(e);
}

pub fn emit_refund_rejected(
    e: &Env,
    refund_id: u32,
    rejected_by: Address,
    rejection_reason: String,
    rejected_at: u64,
) {
    RefundRejected {
        refund_id,
        rejected_by,
        rejection_reason,
        rejected_at,
    }
    .publish(e);
}

pub fn emit_refund_processed(
    e: &Env,
    refund_id: u32,
    customer: Address,
    amount: i128,
    processed_at: u64,
) {
    RefundProcessed {
        refund_id,
        customer,
        amount,
        processed_at,
    }
    .publish(e);
}

pub fn emit_contract_upgraded(e: &Env, old_version: u32, new_version: u32, by_admin: Address) {
    ContractUpgraded {
        old_version,
        new_version,
        by_admin,
    }
    .publish(e);
}

pub fn emit_refund_auto_approved(e: &Env, refund_id: u32, customer: Address, amount: i128) {
    RefundAutoApproved {
        refund_id,
        customer,
        amount,
    }
    .publish(e);
}

pub fn emit_partial_refund_cap_applied(e: &Env, refund_id: u32, remaining_refundable: i128) {
    PartialRefundCapApplied {
        refund_id,
        remaining_refundable,
    }
    .publish(e);
}

pub fn emit_contract_paused(e: &Env, admin: Address, reason: String, timestamp: u64) {
    ContractPaused {
        admin,
        reason,
        timestamp,
    }
    .publish(e);
}

pub fn emit_contract_resumed(e: &Env, admin: Address, timestamp: u64) {
    ContractResumed { admin, timestamp }.publish(e);
}

pub fn emit_refund_auto_approved_whitelist(
    e: &Env,
    refund_id: u32,
    merchant: Address,
    amount: i128,
) {
    RefundAutoApprovedWhitelist {
        refund_id,
        merchant,
        amount,
    }
    .publish(e);
}

pub fn emit_escrow_refund_registered(
    e: &Env,
    refund_id: u32,
    escrow_id: u32,
    buyer: Address,
    amount: i128,
) {
    EscrowRefundRegistered {
        refund_id,
        escrow_id,
        buyer,
        amount,
    }
    .publish(e);
}

pub fn emit_refund_fee_collected(e: &Env, refund_id: u32, fee_amount: i128) {
    RefundFeeCollected {
        refund_id,
        fee_amount,
    }
    .publish(e);
}

pub fn emit_refund_reason_recorded(e: &Env, refund_id: u32, reason_code: u32) {
    RefundReasonRecorded {
        refund_id,
        reason_code,
    }
    .publish(e);
}

pub fn emit_refund_auto_rejected(e: &Env, refund_id: u32, elapsed_seconds: u64) {
    RefundAutoRejected {
        refund_id,
        elapsed_seconds,
    }
    .publish(e);
}

pub fn emit_refund_tier_applied(e: &Env, refund_id: u32, tier_bps: u32, max_refundable: i128) {
    RefundTierApplied {
        refund_id,
        tier_bps,
        max_refundable,
    }
    .publish(e);
}

pub fn emit_merchant_initiated_refund(
    e: &Env,
    refund_id: u32,
    payment_id: u32,
    merchant: Address,
    amount: i128,
    reason_code: u32,
) {
    MerchantInitiatedRefund {
        refund_id,
        payment_id,
        merchant,
        amount,
        reason_code,
    }
    .publish(e);
}

pub fn emit_appeal_resolved(e: &Env, refund_id: u32, approved: bool) {
    AppealResolved {
        refund_id,
        approved,
    }
    .publish(e);
}

pub fn emit_bulk_refund_processed(e: &Env, count: u32, total_amount: i128) {
    BulkRefundProcessed {
        count,
        total_amount,
    }
    .publish(e);
}

pub fn emit_refund_appealed(e: &Env, refund_id: u32, customer: Address) {
    RefundAppealed {
        refund_id,
        customer,
    }
    .publish(e);
}

// --- #166 ---

pub fn emit_refund_cooldown_active(e: &Env, customer: Address, next_eligible_at: u64) {
    RefundCooldownActive {
        customer,
        next_eligible_at,
    }
    .publish(e);
}

// --- #167 ---

pub fn emit_delegate_added(e: &Env, merchant: Address, delegate: Address) {
    DelegateAdded { merchant, delegate }.publish(e);
}

pub fn emit_refund_approved_by_delegate(e: &Env, refund_id: u32, delegate: Address) {
    RefundApprovedByDelegate {
        refund_id,
        delegate,
    }
    .publish(e);
}

// --- #168 ---

pub fn emit_refund_request_cancelled(e: &Env, refund_id: u32, cancelled_by: Address) {
    RefundRequestCancelled {
        refund_id,
        cancelled_by,
    }
    .publish(e);
}

// --- Fraud Score Events ---

/// Event: Fraud score updated for a buyer
#[contractevent]
#[derive(Clone, Debug)]
pub struct FraudScoreUpdated {
    pub buyer: Address,
    pub new_score: u32,
    pub reason: Symbol,
}

/// Event: Buyer blocked for exceeding fraud score threshold
#[contractevent]
#[derive(Clone, Debug)]
pub struct BuyerBlockedForFraud {
    pub buyer: Address,
    pub score: u32,
    pub threshold: u32,
}

/// Event: Buyer's fraud score manually reset by admin
#[contractevent]
#[derive(Clone, Debug)]
pub struct FraudScoreReset {
    pub buyer: Address,
    pub reset_by: Address,
}

/// Event: Fraud score decay applied
#[contractevent]
#[derive(Clone, Debug)]
pub struct FraudScoreDecayApplied {
    pub buyer: Address,
    pub old_score: u32,
    pub new_score: u32,
}

/// Event: Fraud score block threshold updated
#[contractevent]
#[derive(Clone, Debug)]
pub struct FraudBlockThresholdUpdated {
    pub old_threshold: u32,
    pub new_threshold: u32,
}

// --- Helper Emission Functions ---

pub fn emit_fraud_score_updated(e: &Env, buyer: Address, new_score: u32, reason: Symbol) {
    FraudScoreUpdated {
        buyer,
        new_score,
        reason,
    }
    .publish(e);
}

pub fn emit_buyer_blocked_for_fraud(e: &Env, buyer: Address, score: u32, threshold: u32) {
    BuyerBlockedForFraud {
        buyer,
        score,
        threshold,
    }
    .publish(e);
}

pub fn emit_fraud_score_reset(e: &Env, buyer: Address, reset_by: Address) {
    FraudScoreReset { buyer, reset_by }.publish(e);
}

pub fn emit_fraud_score_decay_applied(e: &Env, buyer: Address, old_score: u32, new_score: u32) {
    FraudScoreDecayApplied {
        buyer,
        old_score,
        new_score,
    }
    .publish(e);
}

pub fn emit_fraud_score_block_threshold_updated(e: &Env, old_threshold: u32, new_threshold: u32) {
    FraudBlockThresholdUpdated {
        old_threshold,
        new_threshold,
    }
    .publish(e);
}

pub fn emit_refund_counter_offered(
    e: &Env,
    refund_id: u32,
    merchant: Address,
    counter_amount: i128,
    expires_at: u64,
) {
    RefundCounterOffered {
        refund_id,
        merchant,
        counter_amount,
        expires_at,
    }
    .publish(e);
}

pub fn emit_refund_counter_accepted(e: &Env, refund_id: u32, customer: Address, amount: i128) {
    RefundCounterAccepted {
        refund_id,
        customer,
        amount,
    }
    .publish(e);
}

pub fn emit_refund_counter_rejected(e: &Env, refund_id: u32, customer: Address) {
    RefundCounterRejected {
        refund_id,
        customer,
    }
    .publish(e);
}

pub fn emit_counter_offer_expired(e: &Env, refund_id: u32, resolution: bool, original_amount: i128) {
    CounterOfferExpired {
        refund_id,
        resolution,
        original_amount,
    }
    .publish(e);
}

// --- Issue #228: Refund Merchant Auto-Approval Threshold ---

/// Event: Merchant set their auto-approval threshold
#[contractevent]
#[derive(Clone, Debug)]
pub struct AutoApproveThresholdSet {
    pub merchant: Address,
    pub amount: i128,
}

/// Event: Refund auto-approved because amount <= merchant threshold
#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundApprovedByLimit {
    pub refund_id: u32,
    pub amount: i128,
}

pub fn emit_auto_approve_threshold_set(e: &Env, merchant: Address, amount: i128) {
    AutoApproveThresholdSet { merchant, amount }.publish(e);
}

pub fn emit_refund_auto_approved_by_threshold(e: &Env, refund_id: u32, amount: i128) {
    RefundApprovedByLimit { refund_id, amount }.publish(e);
}

// --- Issue #1172: Per-Reason-Code Auto-Approve Rules ---

/// Event: Merchant set an auto-approve ceiling for a reason code
#[contractevent]
#[derive(Clone, Debug)]
pub struct ReasonAutoApproveSet {
    pub merchant: Address,
    pub reason_code: u32,
    pub max_amount: i128,
}

/// Event: Merchant removed the auto-approve rule for a reason code
#[contractevent]
#[derive(Clone, Debug)]
pub struct ReasonAutoApproveRemoved {
    pub merchant: Address,
    pub reason_code: u32,
}

/// Event: Refund auto-approved by a per-reason-code rule
#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundApprovedByReasonRule {
    pub refund_id: u32,
    pub reason_code: u32,
    pub amount: i128,
}

/// Event: Merchant set the required evidence count for a reason code (#1277)
#[contractevent]
#[derive(Clone, Debug)]
pub struct RequiredEvidenceSet {
    pub merchant: Address,
    pub reason_code: u32,
    pub count: u32,
}

/// Event: Customer submitted evidence for their refund (#1277)
#[contractevent]
#[derive(Clone, Debug)]
pub struct CustomerEvidenceSubmitted {
    pub refund_id: u32,
    pub customer: Address,
    pub count: u32,
}

pub fn emit_required_evidence_set(e: &Env, merchant: Address, reason_code: u32, count: u32) {
    RequiredEvidenceSet {
        merchant,
        reason_code,
        count,
    }
    .publish(e);
}

pub fn emit_customer_evidence_submitted(e: &Env, refund_id: u32, customer: Address, count: u32) {
    CustomerEvidenceSubmitted {
        refund_id,
        customer,
        count,
    }
    .publish(e);
}

pub fn emit_reason_auto_approve_set(e: &Env, merchant: Address, reason_code: u32, max_amount: i128) {
    ReasonAutoApproveSet {
        merchant,
        reason_code,
        max_amount,
    }
    .publish(e);
}

pub fn emit_reason_auto_approve_removed(e: &Env, merchant: Address, reason_code: u32) {
    ReasonAutoApproveRemoved {
        merchant,
        reason_code,
    }
    .publish(e);
}

/// Event: Disputed amount locked in the merchant reserve for a pending appeal
#[contractevent]
#[derive(Clone, Debug)]
pub struct ReserveLockedForAppeal {
    pub refund_id: u32,
    pub merchant: Address,
    pub amount: i128,
}

/// Event: Appeal failed; reserve lock released back to the merchant
#[contractevent]
#[derive(Clone, Debug)]
pub struct AppealReserveReleased {
    pub refund_id: u32,
    pub merchant: Address,
    pub amount: i128,
}

/// Event: Appeal succeeded; locked reserve paid out to the customer
#[contractevent]
#[derive(Clone, Debug)]
pub struct AppealReservePaidOut {
    pub refund_id: u32,
    pub merchant: Address,
    pub recipient: Address,
    pub amount: i128,
}

pub fn emit_reserve_locked_for_appeal(e: &Env, refund_id: u32, merchant: Address, amount: i128) {
    ReserveLockedForAppeal {
        refund_id,
        merchant,
        amount,
    }
    .publish(e);
}

pub fn emit_appeal_reserve_released(e: &Env, refund_id: u32, merchant: Address, amount: i128) {
    AppealReserveReleased {
        refund_id,
        merchant,
        amount,
    }
    .publish(e);
}

pub fn emit_appeal_reserve_paid_out(
    e: &Env,
    refund_id: u32,
    merchant: Address,
    recipient: Address,
    amount: i128,
) {
    AppealReservePaidOut {
        refund_id,
        merchant,
        recipient,
        amount,
    }
    .publish(e);
}

/// Event: Admin set the trusted-customer fast-lane criteria
#[contractevent]
#[derive(Clone, Debug)]
pub struct FastLaneCriteriaSet {
    pub min_completed_payments: u32,
    pub max_fraud_score: u32,
}

/// Event: Merchant opted in to the fast lane
#[contractevent]
#[derive(Clone, Debug)]
pub struct FastLaneOptIn {
    pub merchant: Address,
    pub max_amount: i128,
}

/// Event: Merchant opted out of the fast lane
#[contractevent]
#[derive(Clone, Debug)]
pub struct FastLaneOptOut {
    pub merchant: Address,
}

/// Event: Refund auto-approved through the trusted-customer fast lane
#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundApprovedByFastLane {
    pub refund_id: u32,
    pub customer: Address,
    pub amount: i128,
}

pub fn emit_fast_lane_criteria_set(e: &Env, min_completed_payments: u32, max_fraud_score: u32) {
    FastLaneCriteriaSet {
        min_completed_payments,
        max_fraud_score,
    }
    .publish(e);
}

pub fn emit_fast_lane_opt_in(e: &Env, merchant: Address, max_amount: i128) {
    FastLaneOptIn { merchant, max_amount }.publish(e);
}

pub fn emit_fast_lane_opt_out(e: &Env, merchant: Address) {
    FastLaneOptOut { merchant }.publish(e);
}

pub fn emit_refund_auto_approved_by_fast_lane(
    e: &Env,
    refund_id: u32,
    customer: Address,
    amount: i128,
) {
    RefundApprovedByFastLane {
        refund_id,
        customer,
        amount,
    }
    .publish(e);
}

pub fn emit_refund_auto_approved_by_reason_rule(
    e: &Env,
    refund_id: u32,
    reason_code: u32,
    amount: i128,
) {
    RefundApprovedByReasonRule {
        refund_id,
        reason_code,
        amount,
    }
    .publish(e);
}


// --- Issue #238: Refund Priority ---

/// Event: Priority set or changed on a refund request
#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundPrioritySet {
    pub refund_id: u32,
    pub new_priority: u32, // 0=High, 1=Medium, 2=Low
    pub set_by: Address,
}

pub fn emit_refund_priority_set(e: &Env, refund_id: u32, new_priority: u32, set_by: Address) {
    RefundPrioritySet {
        refund_id,
        new_priority,
        set_by,
    }
    .publish(e);
}

// --- Issue #274: Merchant Reserve Fund ---

pub fn emit_reserve_deposited(e: &Env, merchant: Address, amount: i128) {
    e.events().publish(
        (soroban_sdk::Symbol::new(e, "ReserveDeposited"),),
        (merchant, amount),
    );
}

pub fn emit_reserve_withdrawn(e: &Env, merchant: Address, amount: i128) {
    e.events().publish(
        (soroban_sdk::Symbol::new(e, "ReserveWithdrawn"),),
        (merchant, amount),
    );
}

pub fn emit_reserve_used_for_refund(e: &Env, merchant: Address, refund_id: u32, amount: i128) {
    e.events().publish(
        (soroban_sdk::Symbol::new(e, "ReserveUsedForRefund"),),
        (merchant, refund_id, amount),
    );
}

pub fn emit_merchant_flagged_low_reserve(
    e: &Env,
    merchant: Address,
    current_reserve: i128,
    required_reserve: i128,
) {
    e.events().publish(
        (soroban_sdk::Symbol::new(e, "MerchantFlaggedLowReserve"),),
        (merchant, current_reserve, required_reserve),
    );
}

// --- Issue #276: Merchant Counter-Dispute Evidence Window ---

pub fn emit_merchant_evidence_submitted(
    e: &Env,
    refund_id: u32,
    merchant: Address,
    num_hashes: u32,
    statement_hash: soroban_sdk::BytesN<32>,
) {
    e.events().publish(
        (soroban_sdk::Symbol::new(e, "MerchantEvidenceSubmitted"),),
        (refund_id, merchant, num_hashes, statement_hash),
    );
}

pub fn emit_evidence_period_expired(e: &Env, refund_id: u32, merchant: Address) {
    e.events().publish(
        (soroban_sdk::Symbol::new(e, "EvidencePeriodExpired"),),
        (refund_id, merchant),
    );
}

// --- Store-Credit Voucher Events ---

/// Event: Store-credit voucher issued as alternative to token refund
#[contractevent]
#[derive(Clone, Debug)]
pub struct StoreCreditIssued {
    pub refund_id: u32,
    pub customer: Address,
    pub merchant: Address,
    pub credit_amount: i128,
    pub expiry_ledger: u64,
}

/// Event: Store-credit redeemed against a payment
#[contractevent]
#[derive(Clone, Debug)]
pub struct StoreCreditRedeemed {
    pub payment_id: u32,
    pub customer: Address,
    pub merchant: Address,
    pub amount_used: i128,
    pub remaining_credit: i128,
}

pub fn emit_store_credit_issued(
    e: &Env,
    refund_id: u32,
    customer: Address,
    merchant: Address,
    credit_amount: i128,
    expiry_ledger: u64,
) {
    StoreCreditIssued {
        refund_id,
        customer,
        merchant,
        credit_amount,
        expiry_ledger,
    }
    .publish(e);
}

// --- New Events for #320, #334, #335 ---

/// Event: Merchant published refund policy (#320)
#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundPolicyPublished {
    pub merchant: Address,
    pub eligible_window_ledgers: u32,
    pub max_refund_bps: u32,
}

/// Event: Merchant reserve deposited (#334)
#[contractevent]
#[derive(Clone, Debug)]
pub struct MerchantReserveDeposited {
    pub merchant: Address,
    pub amount: i128,
    pub new_balance: i128,
}

/// Event: Merchant reserve low alert (#334)
#[contractevent]
#[derive(Clone, Debug)]
pub struct MerchantReserveLow {
    pub merchant: Address,
    pub balance: i128,
    pub required_minimum: i128,
}

/// Event: Review extension granted (#335)
#[contractevent]
#[derive(Clone, Debug)]
pub struct ReviewExtensionGranted {
    pub refund_id: u32,
    pub new_deadline_ledger: u32,
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct ReserveRequirementWaived {
    pub merchant: Address,
    pub expiry_ledger: u32,
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundPolicyUpdated {
    pub merchant: Address,
}

pub fn emit_refund_policy_published(
    e: &Env,
    merchant: Address,
    eligible_window_ledgers: u32,
    max_refund_bps: u32,
) {
    RefundPolicyPublished {
        merchant,
        eligible_window_ledgers,
        max_refund_bps,
    }
    .publish(e);
}

pub fn emit_merchant_reserve_deposited(
    e: &Env,
    merchant: Address,
    amount: i128,
    new_balance: i128,
) {
    MerchantReserveDeposited {
        merchant,
        amount,
        new_balance,
    }
    .publish(e);
}

pub fn emit_merchant_reserve_low(
    e: &Env,
    merchant: Address,
    balance: i128,
    required_minimum: i128,
) {
    MerchantReserveLow {
        merchant,
        balance,
        required_minimum,
    }
    .publish(e);
}

pub fn emit_review_extension_granted(e: &Env, refund_id: u32, new_deadline_ledger: u32) {
    ReviewExtensionGranted {
        refund_id,
        new_deadline_ledger,
    }
    .publish(e);
}

pub fn emit_reserve_requirement_waived(e: &Env, merchant: Address, expiry_ledger: u32) {
    ReserveRequirementWaived {
        merchant,
        expiry_ledger,
    }
    .publish(e);
}

pub fn emit_refund_policy_updated(e: &Env, merchant: Address) {
    RefundPolicyUpdated { merchant }.publish(e);
}

/// Event: legacy (#274) reserve balance migrated into canonical (#334) reserve (#585)
#[contractevent]
#[derive(Clone, Debug)]
pub struct MerchantReserveMigrated {
    pub merchant: Address,
    pub migrated_amount: i128,
    pub new_canonical_balance: i128,
}

pub fn emit_merchant_reserve_migrated(
    e: &Env,
    merchant: Address,
    migrated_amount: i128,
    new_canonical_balance: i128,
) {
    MerchantReserveMigrated {
        merchant,
        migrated_amount,
        new_canonical_balance,
    }
    .publish(e);
}

pub fn emit_store_credit_redeemed(
    e: &Env,
    payment_id: u32,
    customer: Address,
    merchant: Address,
    amount_used: i128,
    remaining_credit: i128,
) {
    StoreCreditRedeemed {
        payment_id,
        customer,
        merchant,
        amount_used,
        remaining_credit,
    }
    .publish(e);
}

/// Event: Expired store credit converted into a token refund from the merchant reserve (#1278)
#[contractevent]
#[derive(Clone, Debug)]
pub struct StoreCreditConverted {
    pub refund_id: u32,
    pub merchant: Address,
    pub customer: Address,
    pub amount: i128,
    pub remaining_reserve: i128,
}

pub fn emit_store_credit_converted(
    e: &Env,
    refund_id: u32,
    merchant: Address,
    customer: Address,
    amount: i128,
    remaining_reserve: i128,
) {
    StoreCreditConverted {
        refund_id,
        merchant,
        customer,
        amount,
        remaining_reserve,
    }
    .publish(e);
}

/// Event: Store-credit conversion deferred because the available reserve cannot cover it (#1278)
#[contractevent]
#[derive(Clone, Debug)]
pub struct StoreCreditConversionDeferred {
    pub refund_id: u32,
    pub merchant: Address,
    pub customer: Address,
    pub required: i128,
    pub available_reserve: i128,
}

pub fn emit_store_credit_conversion_deferred(
    e: &Env,
    refund_id: u32,
    merchant: Address,
    customer: Address,
    required: i128,
    available_reserve: i128,
) {
    StoreCreditConversionDeferred {
        refund_id,
        merchant,
        customer,
        required,
        available_reserve,
    }
    .publish(e);
}

// ─── Feature: Escalating Mediation Timeline ──────────────────────────────────

#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundEscalated {
    pub refund_id: u32,
    pub escalated_by: Address,
    pub senior_arbiter: Address,
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct EscalatedRefundResolved {
    pub refund_id: u32,
    pub senior_arbiter: Address,
    pub approved: bool,
    pub resolution_hash: BytesN<32>,
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundAutoApprovedSeniorMiss {
    pub refund_id: u32,
}

pub fn emit_refund_escalated(
    e: &Env,
    refund_id: u32,
    escalated_by: Address,
    senior_arbiter: Address,
) {
    RefundEscalated {
        refund_id,
        escalated_by,
        senior_arbiter,
    }
    .publish(e);
}

pub fn emit_escalated_refund_resolved(
    e: &Env,
    refund_id: u32,
    senior_arbiter: Address,
    approved: bool,
    resolution_hash: BytesN<32>,
) {
    EscalatedRefundResolved {
        refund_id,
        senior_arbiter,
        approved,
        resolution_hash,
    }
    .publish(e);
}

pub fn emit_refund_auto_approved_senior_miss(e: &Env, refund_id: u32) {
    RefundAutoApprovedSeniorMiss { refund_id }.publish(e);
}

// ─── Feature: Customer Abuse Score ───────────────────────────────────────────

#[contractevent]
#[derive(Clone, Debug)]
pub struct CustomerAbuseScoreUpdated {
    pub customer: Address,
    pub new_score: u32,
    pub delta: u32,
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct CustomerBlockedForAbuse {
    pub customer: Address,
    pub blocked_until_ledger: u64,
}

pub fn emit_customer_abuse_score_updated(e: &Env, customer: Address, new_score: u32, delta: u32) {
    CustomerAbuseScoreUpdated {
        customer,
        new_score,
        delta,
    }
    .publish(e);
}

pub fn emit_customer_blocked_for_abuse(e: &Env, customer: Address, blocked_until_ledger: u64) {
    CustomerBlockedForAbuse {
        customer,
        blocked_until_ledger,
    }
    .publish(e);
}

// ─── Issue #349: Partial Refund Processed ────────────────────────────────────

/// Event: A partial refund was processed; tracks cumulative progress per payment.
#[contractevent]
#[derive(Clone, Debug)]
pub struct PartialRefundProcessed {
    pub payment_id: u32,
    pub refund_amount: i128,
    pub remaining_amount: i128,
}

pub fn emit_partial_refund_processed(
    e: &Env,
    payment_id: u32,
    refund_amount: i128,
    remaining_amount: i128,
) {
    PartialRefundProcessed {
        payment_id,
        refund_amount,
        remaining_amount,
    }
    .publish(e);
}

// ─── Feature: Cross-Contract Refund Registration ─────────────────────────────

#[contractevent]
#[derive(Clone, Debug)]
pub struct CrossContractRefundRegistered {
    pub refund_id: u32,
    pub origin_contract: Address,
    pub origin_id: u32,
    pub customer: Address,
    pub amount: i128,
}

pub fn emit_cross_contract_refund_registered(
    e: &Env,
    refund_id: u32,
    origin_contract: Address,
    origin_id: u32,
    customer: Address,
    amount: i128,
) {
    CrossContractRefundRegistered {
        refund_id,
        origin_contract,
        origin_id,
        customer,
        amount,
    }
    .publish(e);
}

// ─── Issue #355: Configurable Abuse Score Decay ───────────────────────────────

/// Event: Abuse score decayed due to elapsed time without new violations
#[contractevent]
#[derive(Clone, Debug)]
pub struct AbuseScoreDecayed {
    pub buyer: Address,
    pub old_score: u32,
    pub new_score: u32,
    pub periods_elapsed: u32,
}

pub fn emit_abuse_score_decayed(
    e: &Env,
    buyer: Address,
    old_score: u32,
    new_score: u32,
    periods_elapsed: u32,
) {
    AbuseScoreDecayed {
        buyer,
        old_score,
        new_score,
        periods_elapsed,
    }
    .publish(e);
}

// ─── Issue #365: Evidence Hash Anchoring ─────────────────────────────────────

/// Event: Evidence content hash anchored on-chain for a refund (#365)
#[contractevent]
#[derive(Clone, Debug)]
pub struct EvidenceAnchored {
    pub refund_id: u32,
    pub submitter: Address,
    pub content_hash: BytesN<32>,
    pub timestamp: u64,
}

pub fn emit_evidence_anchored(
    e: &Env,
    refund_id: u32,
    submitter: Address,
    content_hash: BytesN<32>,
    timestamp: u64,
) {
    EvidenceAnchored {
        refund_id,
        submitter,
        content_hash,
        timestamp,
    }
    .publish(e);
}

// ─── Merchant Restocking Fee ─────────────────────────────────────────────────

/// Event: Admin updated the maximum restocking fee cap
#[contractevent]
#[derive(Clone, Debug)]
pub struct MaxRestockingFeeSet {
    pub max_bps: u32,
}

pub fn emit_max_restocking_fee_set(e: &Env, max_bps: u32) {
    MaxRestockingFeeSet { max_bps }.publish(e);
}

/// Event: Merchant configured a restocking fee (reason_code None = default)
#[contractevent]
#[derive(Clone, Debug)]
pub struct RestockingFeeSet {
    pub merchant: Address,
    pub reason_code: Option<u32>,
    pub fee_bps: u32,
}

pub fn emit_restocking_fee_set(e: &Env, merchant: Address, reason_code: Option<u32>, fee_bps: u32) {
    RestockingFeeSet {
        merchant,
        reason_code,
        fee_bps,
    }
    .publish(e);
}

/// Event: Merchant recorded the shipping amount charged on a payment
#[contractevent]
#[derive(Clone, Debug)]
pub struct PaymentShippingSet {
    pub payment_id: u32,
    pub merchant: Address,
    pub shipping_amount: i128,
}

pub fn emit_payment_shipping_set(
    e: &Env,
    payment_id: u32,
    merchant: Address,
    shipping_amount: i128,
) {
    PaymentShippingSet {
        payment_id,
        merchant,
        shipping_amount,
    }
    .publish(e);
}

/// Event: Merchant set whether shipping on its payments is non-refundable
#[contractevent]
#[derive(Clone, Debug)]
pub struct ShippingNonRefundableSet {
    pub merchant: Address,
    pub non_refundable: bool,
}

pub fn emit_shipping_non_refundable_set(e: &Env, merchant: Address, non_refundable: bool) {
    ShippingNonRefundableSet {
        merchant,
        non_refundable,
    }
    .publish(e);
}

/// Event: Restocking fee deducted from an approved refund
#[contractevent]
#[derive(Clone, Debug)]
pub struct RestockingFeeApplied {
    pub refund_id: u32,
    pub merchant: Address,
    pub fee_bps: u32,
    pub fee_amount: i128,
}

pub fn emit_restocking_fee_applied(
    e: &Env,
    refund_id: u32,
    merchant: Address,
    fee_bps: u32,
    fee_amount: i128,
) {
    RestockingFeeApplied {
        refund_id,
        merchant,
        fee_bps,
        fee_amount,
    }
    .publish(e);
}

// ─── Product Recall Events ───────────────────────────────────────────────────

/// Event: Merchant declared a product recall
#[contractevent]
#[derive(Clone, Debug)]
pub struct RecallDeclared {
    pub recall_id: u32,
    pub merchant: Address,
    pub recall_id_hash: BytesN<32>,
    pub payment_count: u32,
    pub refund_bps: u32,
    pub locked_amount: i128,
    pub claim_deadline: u64,
}

#[allow(clippy::too_many_arguments)]
pub fn emit_recall_declared(
    e: &Env,
    recall_id: u32,
    merchant: Address,
    recall_id_hash: BytesN<32>,
    payment_count: u32,
    refund_bps: u32,
    locked_amount: i128,
    claim_deadline: u64,
) {
    RecallDeclared {
        recall_id,
        merchant,
        recall_id_hash,
        payment_count,
        refund_bps,
        locked_amount,
        claim_deadline,
    }
    .publish(e);
}

/// Event: Customer claimed a recall refund
#[contractevent]
#[derive(Clone, Debug)]
pub struct RecallRefundClaimed {
    pub recall_id: u32,
    pub payment_id: u32,
    pub customer: Address,
    pub amount: i128,
}

pub fn emit_recall_refund_claimed(
    e: &Env,
    recall_id: u32,
    payment_id: u32,
    customer: Address,
    amount: i128,
) {
    RecallRefundClaimed {
        recall_id,
        payment_id,
        customer,
        amount,
    }
    .publish(e);
}

/// Event: Merchant closed a recall and released unclaimed reserve
#[contractevent]
#[derive(Clone, Debug)]
pub struct RecallClosed {
    pub recall_id: u32,
    pub merchant: Address,
    pub released_amount: i128,
}

pub fn emit_recall_closed(e: &Env, recall_id: u32, merchant: Address, released_amount: i128) {
    RecallClosed {
        recall_id,
        merchant,
        released_amount,
    }
    .publish(e);
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundDestinationSet {
    pub refund_id: u32,
    pub customer: Address,
    pub destination: Address,
}

pub fn emit_refund_destination_set(e: &Env, refund_id: u32, customer: Address, destination: Address) {
    RefundDestinationSet { refund_id, customer, destination }.publish(e);
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct AlternateDestinationPolicySet {
    pub merchant: Address,
    pub allow: bool,
}

pub fn emit_alternate_destination_policy_set(e: &Env, merchant: Address, allow: bool) {
    AlternateDestinationPolicySet { merchant, allow }.publish(e);
}

// --- #1171: SLA penalty ---

#[contractevent]
#[derive(Clone, Debug)]
pub struct SlaPenaltyBpsSet {
    pub sla_penalty_bps: u32,
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct SlaPenaltyPaid {
    pub refund_id: u32,
    pub merchant: Address,
    pub recipient: Address,
    pub amount: i128,
}

pub fn emit_sla_penalty_bps_set(e: &Env, sla_penalty_bps: u32) {
    SlaPenaltyBpsSet { sla_penalty_bps }.publish(e);
}

pub fn emit_sla_penalty_paid(e: &Env, refund_id: u32, merchant: Address, recipient: Address, amount: i128) {
    SlaPenaltyPaid { refund_id, merchant, recipient, amount }.publish(e);
}

// --- #1180: Line-item refunds ---

#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundLineItemsRecorded {
    pub refund_id: u32,
    pub payment_id: u32,
    pub line_item_indices: Vec<u32>,
}

pub fn emit_refund_line_items_recorded(e: &Env, refund_id: u32, payment_id: u32, line_item_indices: Vec<u32>) {
    RefundLineItemsRecorded { refund_id, payment_id, line_item_indices }.publish(e);
}

// --- #1174: Per-delegate approval caps ---

#[contractevent]
#[derive(Clone, Debug)]
pub struct DelegateLimitSet {
    pub merchant: Address,
    pub delegate: Address,
    pub max_approve_amount: Option<i128>,
}

pub fn emit_delegate_limit_set(
    e: &Env,
    merchant: Address,
    delegate: Address,
    max_approve_amount: Option<i128>,
) {
    DelegateLimitSet {
        merchant,
        delegate,
        max_approve_amount,
    }
    .publish(e);
}

// --- #1283: Per-delegate rolling daily approval cap ---

#[contractevent]
#[derive(Clone, Debug)]
pub struct DelegateDailyCapSet {
    pub merchant: Address,
    pub delegate: Address,
    /// None = the daily cap was cleared.
    pub daily_cap: Option<i128>,
}

pub fn emit_delegate_daily_cap_set(
    e: &Env,
    merchant: Address,
    delegate: Address,
    daily_cap: Option<i128>,
) {
    DelegateDailyCapSet {
        merchant,
        delegate,
        daily_cap,
    }
    .publish(e);
}

// --- #1176: Approval revocation ---

/// Event: merchant revoked an approval; the customer may appeal until `appeal_deadline`.
#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundApprovalRevoked {
    pub refund_id: u32,
    pub merchant: Address,
    pub customer: Address,
    pub reason_hash: BytesN<32>,
    pub appeal_deadline: u64,
}

pub fn emit_refund_approval_revoked(
    e: &Env,
    refund_id: u32,
    merchant: Address,
    customer: Address,
    reason_hash: BytesN<32>,
    appeal_deadline: u64,
) {
    RefundApprovalRevoked {
        refund_id,
        merchant,
        customer,
        reason_hash,
        appeal_deadline,
    }
    .publish(e);
}

// --- #1177: Installment plans ---

#[contractevent]
#[derive(Clone, Debug)]
pub struct InstallmentPlanProposed {
    pub refund_id: u32,
    pub merchant: Address,
    pub installment_count: u32,
    pub installment_amount: i128,
    pub interval_seconds: u64,
}

pub fn emit_installment_plan_proposed(
    e: &Env,
    refund_id: u32,
    merchant: Address,
    installment_count: u32,
    installment_amount: i128,
    interval_seconds: u64,
) {
    InstallmentPlanProposed {
        refund_id,
        merchant,
        installment_count,
        installment_amount,
        interval_seconds,
    }
    .publish(e);
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct InstallmentPlanAccepted {
    pub refund_id: u32,
    pub customer: Address,
    pub first_due_at: u64,
}

pub fn emit_installment_plan_accepted(e: &Env, refund_id: u32, customer: Address, first_due_at: u64) {
    InstallmentPlanAccepted {
        refund_id,
        customer,
        first_due_at,
    }
    .publish(e);
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct InstallmentPaid {
    pub refund_id: u32,
    pub installment_number: u32,
    pub amount: i128,
    pub paid_amount: i128,
    pub remaining_amount: i128,
}

pub fn emit_installment_paid(
    e: &Env,
    refund_id: u32,
    installment_number: u32,
    amount: i128,
    paid_amount: i128,
    remaining_amount: i128,
) {
    InstallmentPaid {
        refund_id,
        installment_number,
        amount,
        paid_amount,
        remaining_amount,
    }
    .publish(e);
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct InstallmentMissed {
    pub refund_id: u32,
    pub paid_count: u32,
    pub remaining_amount: i128,
    pub due_at: u64,
}

pub fn emit_installment_missed(
    e: &Env,
    refund_id: u32,
    paid_count: u32,
    remaining_amount: i128,
    due_at: u64,
) {
    InstallmentMissed {
        refund_id,
        paid_count,
        remaining_amount,
        due_at,
    }
    .publish(e);
}

// --- #1170: Refunds paid in a customer-preferred token ---

#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundSwapRouterSet {
    pub router: Option<Address>,
}

pub fn emit_refund_swap_router_set(e: &Env, router: Option<Address>) {
    RefundSwapRouterSet { router }.publish(e);
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundSwapMaxSlippageSet {
    pub max_slippage_bps: u32,
}

pub fn emit_refund_swap_max_slippage_set(e: &Env, max_slippage_bps: u32) {
    RefundSwapMaxSlippageSet { max_slippage_bps }.publish(e);
}

/// Customer asked to be refunded in `preferred_token` instead of `token`.
#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundPreferredTokenSet {
    pub refund_id: u32,
    pub token: Address,
    pub preferred_token: Address,
}

pub fn emit_refund_preferred_token_set(
    e: &Env,
    refund_id: u32,
    token: Address,
    preferred_token: Address,
) {
    RefundPreferredTokenSet { refund_id, token, preferred_token }.publish(e);
}

/// Refund was swapped and paid in the customer's preferred token.
#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundPaidInPreferredToken {
    pub refund_id: u32,
    pub token_in: Address,
    pub token_out: Address,
    pub amount_in: i128,
    pub amount_out: i128,
}

pub fn emit_refund_paid_in_preferred_token(
    e: &Env,
    refund_id: u32,
    token_in: Address,
    token_out: Address,
    amount_in: i128,
    amount_out: i128,
) {
    RefundPaidInPreferredToken { refund_id, token_in, token_out, amount_in, amount_out }.publish(e);
}

/// Preferred-token swap could not be performed; refund paid in the original token.
#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundSwapFailed {
    pub refund_id: u32,
    pub token: Address,
    pub preferred_token: Address,
    pub amount: i128,
    pub reason: Symbol,
}

pub fn emit_refund_swap_failed(
    e: &Env,
    refund_id: u32,
    token: Address,
    preferred_token: Address,
    amount: i128,
    reason: Symbol,
) {
    RefundSwapFailed { refund_id, token, preferred_token, amount, reason }.publish(e);
}

// --- #1284: Multisig approval for large refunds ---

/// Event: Merchant set or replaced its refund multisig policy
#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundMultisigPolicySet {
    pub merchant: Address,
    pub amount_threshold: i128,
    pub threshold: u32,
    pub approver_count: u32,
}

/// Event: Merchant removed its refund multisig policy
#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundMultisigPolicyRemoved {
    pub merchant: Address,
}

/// Event: An approver's approval was recorded for a pending large refund
#[contractevent]
#[derive(Clone, Debug)]
pub struct RefundApprovalRecorded {
    pub refund_id: u32,
    pub approver: Address,
    pub approvals: u32,
}

pub fn emit_refund_multisig_policy_set(
    e: &Env,
    merchant: Address,
    amount_threshold: i128,
    threshold: u32,
    approver_count: u32,
) {
    RefundMultisigPolicySet {
        merchant,
        amount_threshold,
        threshold,
        approver_count,
    }
    .publish(e);
}

pub fn emit_refund_multisig_policy_removed(e: &Env, merchant: Address) {
    RefundMultisigPolicyRemoved { merchant }.publish(e);
}

pub fn emit_refund_approval_recorded(e: &Env, refund_id: u32, approver: Address, approvals: u32) {
    RefundApprovalRecorded {
        refund_id,
        approver,
        approvals,
    }
    .publish(e);
}

/// #1282: Customer paid the appeal fee when appealing a rejected refund.
#[contractevent]
#[derive(Clone, Debug)]
pub struct AppealFeeCollected {
    pub refund_id: u32,
    pub token: Address,
    pub amount: i128,
}

pub fn emit_appeal_fee_collected(e: &Env, refund_id: u32, token: Address, amount: i128) {
    AppealFeeCollected { refund_id, token, amount }.publish(e);
}

/// #1282: Appeal fee settled. `refunded` = true: paid back to the customer;
/// false: forfeited to the fee recipient.
#[contractevent]
#[derive(Clone, Debug)]
pub struct AppealFeeSettled {
    pub refund_id: u32,
    pub token: Address,
    pub amount: i128,
    pub refunded: bool,
}

pub fn emit_appeal_fee_settled(
    e: &Env,
    refund_id: u32,
    token: Address,
    amount: i128,
    refunded: bool,
) {
    AppealFeeSettled { refund_id, token, amount, refunded }.publish(e);
}
