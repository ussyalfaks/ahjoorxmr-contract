#![no_std]
use ahjoor_token_whitelist::TokenWhitelistClient;
use soroban_sdk::{
    contract, contracterror, contractevent, contractimpl, contracttype, panic_with_error, token,
    xdr::ToXdr, Address, Bytes,
    BytesN, Env, Map, String, Symbol, Vec,
};

// --- Storage TTL Constants ---
const INSTANCE_LIFETIME_THRESHOLD: u32 = 100_000;
const INSTANCE_BUMP_AMOUNT: u32 = 120_000;

const PERSISTENT_LIFETIME_THRESHOLD: u32 = 100_000;
const PERSISTENT_BUMP_AMOUNT: u32 = 120_000;

/// Upper bound for the admin-configured fast-lane payment history requirement,
/// and the most payment records scanned when evaluating a customer, so the
/// eligibility check stays within the contract's CPU budget.
const MAX_FAST_LANE_MIN_PAYMENTS: u32 = 100;
const MAX_FAST_LANE_PAYMENT_SCAN: u32 = 200;

/// #1276: Maximum width of a `get_merchant_refund_rate` window, in ledgers
/// (`to_ledger - from_ledger`). 518_400 ≈ 30 days at ~5s/ledger.
const MAX_REFUND_RATE_WINDOW_LEDGERS: u32 = 518_400;

/// #582: Minimum allowed `dispute_window`, in seconds (1 hour), below which
/// `auto_approve_refund` would become callable immediately or near-immediately
/// after a refund request, defeating the intended merchant review window.
const MIN_DISPUTE_WINDOW_SECONDS: u64 = 3_600;

// ---------------------------------------------------------------------------
// Minimal payment contract client — only the fields we need from get_payment.
// ---------------------------------------------------------------------------
mod payment_contract {
    use soroban_sdk::{
        contractclient, contracttype, Address, BytesN, Env, Map, String, Symbol, Vec,
    };

    #[contracttype]
    #[derive(Clone, Debug, Eq, PartialEq)]
    pub enum PaymentStatus {
        Pending = 0,
        Completed = 1,
        Refunded = 2,
        Disputed = 3,
        Expired = 4,
        ScheduledPending = 5,
    }

    #[contracttype]
    #[derive(Clone, Debug, Eq, PartialEq)]
    pub struct SplitRecipient {
        pub recipient: Address,
        pub bps: u32,
    }

    #[contracttype]
    #[derive(Clone, Debug, Eq, PartialEq)]
    pub struct Payment {
        pub id: u32,
        pub customer: Address,
        pub merchant: Address,
        pub amount: i128,
        pub token: Address,
        pub status: PaymentStatus,
        pub created_at: u64,
        pub expires_at: u64,
        pub refunded_amount: i128,
        pub reference: Option<String>,
        pub metadata: Option<Map<String, String>>,
        pub split_recipients: Option<Vec<SplitRecipient>>,
        pub execute_after: u64,
        pub category: Option<Symbol>,
        pub tags: Option<Vec<Symbol>>,
        pub capture_deadline: u64,
        pub external_id: Option<BytesN<32>>,
        pub tipping_enabled: bool,
        pub extension_count: u32,
        pub tax_collected: i128,
    }

    #[allow(dead_code)]
    #[contractclient(name = "PaymentContractClient")]
    pub trait PaymentContractInterface {
        fn get_payment(env: Env, payment_id: u32) -> Payment;
        fn get_customer_payments(env: Env, customer: Address) -> Vec<u32>;
        fn get_invoice_hash(env: Env, payment_id: u32) -> Option<BytesN<32>>;
        fn get_merchant_payments_in_range(
            env: Env,
            merchant: Address,
            from_ledger: u32,
            to_ledger: u32,
        ) -> u32;
        fn get_subscription_prorated_refund(env: Env, subscription_id: u32) -> (Address, i128);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[contracttype]
pub enum RefundStatus {
    Requested = 0,
    Approved = 1,
    Rejected = 2,
    Processed = 3,
    UnderAppeal = 4,
    /// Terminal status: refund request was cancelled before approval (#168)
    Cancelled = 5,
    /// Merchant has made a counter-offer; awaiting customer response
    CounterOffered = 6,
    /// #245: Merchant approved a partial amount; funds transferred; no further action possible.
    PartiallyApproved = 7,
    /// #276: Merchant submitted evidence; awaiting admin adjudication.
    EvidenceSubmitted = 8,
    /// #276: Evidence window expired without merchant submission.
    EvidencePeriodExpired = 9,
    /// Escalated to senior arbiter after primary reviewer missed deadline.
    EscalatedToSenior = 10,
    /// Cross-contract refund registered from a whitelisted origin contract.
    CrossContractRefunded = 11,
    /// Auto-approved due to merchant non-response (#335)
    AutoApproved = 12,
    /// #1176: Merchant revoked its approval before processing; customer may appeal.
    ApprovalRevoked = 13,
    /// #1177: Customer accepted a merchant installment plan; being paid in installments.
    InInstallments = 14,
}

/// #238: Priority label for refund requests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[contracttype]
pub enum Priority {
    High = 0,
    Medium = 1,
    Low = 2,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Refund {
    pub id: u32,
    pub payment_id: u32,
    pub customer: Address,
    pub merchant: Address,
    pub amount: i128,
    pub token: Address,
    pub status: RefundStatus,
    pub reason: String,
    pub reason_code: u32,
    pub requested_at: u64,
    /// Ledger sequence at which the refund was requested (#583 SLA tracking).
    pub requested_ledger: u32,
    pub approved_at: Option<u64>,
    pub processed_at: Option<u64>,
    pub rejected_at: Option<u64>,
    pub auto_approved_source: Option<String>, // "whitelist" or "dispute_window"
    pub escrow_id: Option<u32>,               // For cross-contract escrow refunds
    pub fee_amount: Option<i128>,             // Fee deducted on processing
    /// #238: Priority label; defaults to Medium.
    pub priority: Priority,
    /// #276: Ledger sequence by which merchant must submit evidence.
    pub merch_response_deadline: u32,
    /// #276: Whether merchant has submitted evidence.
    pub evidence_submitted: bool,
    /// Ledger by which the primary reviewer must resolve (0 = not configured).
    pub primary_review_deadline_ledger: u32,
    /// Ledger by which the senior arbiter must resolve (0 = not escalated).
    pub senior_review_deadline_ledger: u32,
    /// Origin contract address for cross-contract refunds (None for customer-initiated).
    pub origin_contract: Option<Address>,
    /// Ledger by which merchant must respond before auto-approval (#335)
    pub auto_approval_deadline_ledger: u32,
    /// Whether merchant has requested an extension (#335)
    pub extension_requested: bool,
    /// Merchant restocking fee deducted when the refund was approved (0 = none).
    pub restocking_fee: i128,
    /// Customer-designated address that receives the refund instead of the
    /// original payer (None = the payer). Set via `request_refund_to`.
    pub destination: Option<Address>,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RefundStats {
    pub total_requested: u32,
    pub total_approved: u32,
    pub total_rejected: u32,
    pub total_processed: u32,
    pub total_amount_refunded: i128,
}

/// #583: Per-merchant refund SLA tracking.
/// Running sums of response times (in ledgers) from refund request to merchant
/// response (approve, reject or counter-offer). Auto-approved requests are
/// counted separately; missed deadlines increment `missed_count`.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MerchantRefundSLA {
    pub total_response_ledgers: u64,
    pub responded_count: u32,
    pub max_response_ledgers: u32,
    pub missed_count: u32,
    pub auto_approved_count: u32,
}

#[derive(Clone)]
#[contracttype]
pub enum DataKey {
    Admin,
    Paused,
    PauseReason,
    RefundCounter,
    ContractVersion,
    MigrationCompleted(u32),
    Refund(u32),
    /// Address of the payment contract for cross-contract validation (#64).
    PaymentContractAddress,
    /// Index: customer → Vec<u32> of refund IDs
    CustomerRefunds(Address),
    /// Index: merchant → Vec<u32> of refund IDs
    MerchantRefunds(Address),
    /// Index: payment_id → Vec<u32> of refund IDs
    PaymentRefunds(u32),
    /// Dispute window in seconds; after this period a Requested refund can be auto-approved.
    DisputeWindow,
    /// Cumulative refunded amount per payment_id (#165).
    RefundedAmount(u32),
    /// Cumulative processed (disbursed) refund amount per payment_id (#349).
    PaymentRefundedAmount(u32),
    /// Whitelist of auto-approved merchants (Issue #163)
    AutoApprovedMerchants,
    /// Escrow contract address for cross-contract refund registration (Issue #162)
    EscrowContractAddress,
    /// Global refund statistics (Issue #161)
    GlobalRefundStats,
    /// Per-merchant refund statistics (Issue #161)
    MerchantRefundStats(Address),
    /// Refund processing fee in basis points (Issue #160)
    RefundFeeBps,
    /// Fee recipient address (Issue #160)
    FeeRecipient,
    /// Index: (merchant, reason_code) → Vec<u32> of refund IDs (#157)
    ReasonCodeRefunds(Address, u32),
    /// Count of refunds per (merchant, reason_code) (#157)
    ReasonCodeCount(Address, u32),
    /// Global auto-reject window in seconds (#158)
    AutoRejectWindow,
    /// Per-refund deadline extension in seconds (#158)
    RefundDeadlineExtension(u32),
    /// Appeal window in seconds after rejection (#159)
    AppealWindow,
    /// Ordered queue of pending (Requested) refund IDs (#164)
    PendingRefundQueue,
    /// Tiered refund policy: Vec<(max_seconds_since_payment, refund_bps)>.
    RefundTiers,
    /// Cooldown period in seconds between customer refund requests (#166)
    RefundCooldown,
    /// Last refund request timestamp per customer (#166) — stored in temporary storage
    LastRefundRequest(Address),
    /// List of approved delegate addresses per merchant (#167)
    MerchantDelegates(Address),
    /// Window in seconds during which a customer can cancel their own request (#168)
    CustomerCancelWindow,
    /// Token whitelist contract address
    TokenWhitelistContract,
    /// Fraud score per buyer address
    FraudScore(Address),
    /// Admin-configurable threshold for blocking refund requests
    FraudScoreBlockThreshold,
    /// Last fraud score update timestamp for decay calculation
    FraudScoreLastUpdate(Address),
    /// Fraud score decay interval in seconds (default: 30 days)
    FraudScoreDecayInterval,
    /// Counter-offer record per refund_id
    CounterOffer(u32),
    /// Configurable counter-offer expiry window in seconds
    CounterOfferExpirySeconds,
    /// Default resolution on counter-offer expiry: true = accept original, false = reject
    CounterOfferDefaultResolution,
    /// #217: admin-configurable max batch size for batch refund operations
    MaxBatchSize,
    /// Per-merchant auto-approval threshold amount (#228)
    AutoApproveThreshold(Address),
    /// Global fraud score cap for auto-approval (#228)
    AutoApproveFraudScoreCap,
    /// #238: Sorted admin queue (Vec<u32> of refund IDs ordered by priority then timestamp)
    AdminRefundQueue,
    /// #274: Reserve ratio in basis points (e.g. 200 = 2%)
    ReserveRatioBps,
    /// #274: Per-merchant reserve balance
    MerchantReserve(Address),
    /// #274: Trailing 30-day payment volume per merchant (updated on payment creation)
    MerchantVolume(Address),
    /// #274: Flag: merchant is non-compliant (below reserve minimum)
    MerchantFlagged(Address),
    /// #276: Admin-configurable merchant response window in ledgers
    MerchantResponseWindow,
    /// #276: Evidence submitted per refund_id
    RefundEvidence(u32),
    /// Store-credit voucher record keyed by (merchant, customer)
    StoreCredit(Address, Address),
}

/// Overflow key enum — DataKey is capped at 50 variants by the soroban XDR limit.
#[derive(Clone)]
#[contracttype]
pub enum DataKey2 {
    /// Admin-configurable max bonus BPS above refund amount for store-credit vouchers
    MaxVoucherBonusBps,

    // --- Feature: Escalating Mediation Timeline ---
    /// Admin-configured default primary review window in ledgers
    PrimaryReviewDeadlineLedgers,
    /// Admin-configured senior review window in ledgers
    SeniorReviewDeadlineLedgers,
    /// Registered senior arbiter address
    SeniorArbiter,
    /// Flag: auto-approve refund if senior arbiter also misses their deadline
    AutoApproveOnSeniorMiss,

    // --- Feature: Customer Abuse Score ---
    /// Per-customer abuse record
    CustomerAbuseRecord(Address),
    /// Admin-configurable abuse score block threshold
    AbuseBlockThreshold,
    /// Ledgers a customer is blocked after hitting the abuse threshold
    BlockDurationLedgers,
    /// Ledger window for detecting rapid submissions
    RapidSubmissionWindowLedgers,
    /// Vec<Address> of every customer who has ever had an abuse record
    /// touched, used to drive `list_abuse_flagged_customers` (#580).
    AbuseTrackedCustomers,

    // --- Feature: Cross-Contract Refund Registration ---
    /// Vec<Address> of whitelisted origin contracts
    CrossContractWhitelist,
    /// Vec<u32> tracking cross-contract refund IDs for admin queue
    CrossContractRefundQueue,

    // --- Feature: Merchant Reserve Requirement (#334) ---
    /// Minimum reserve in basis points of monthly volume
    MinReserveBpsOfMonthlyVolume,
    /// Per-merchant reserve balance
    MerchantReserveBalance(Address),
    /// Alert threshold for low reserve in basis points
    ReserveAlertThresholdBps,
    /// Waiver expiry ledger per merchant (#334)
    ReserveWaiverExpiryLedger(Address),

    // --- Feature: Auto-Approval on Non-Response (#335) ---
    /// Deadline for merchant response in ledgers
    MerchantResponseDeadlineLedgers,
    /// Ledger by which merchant must respond for refund (#335)
    RefundMerchantDeadlineLedger(u32),
    /// Whether extension has been used for refund (#335)
    RefundExtensionUsed(u32),
    /// Extension duration in ledgers (#335)
    RefundExtensionLedgers,
    /// Merchant is exempt from auto-approval on non-response (#335)
    MerchantAutoApproveExempt(Address),
    /// Token accepted for merchant reserve deposits (#334)
    ReserveToken,
    /// Admin default refund policy for merchants without their own policy (#320)
    GlobalRefundPolicy,

    // --- Feature: Merchant On-Chain Refund Policy (#320) ---
    /// Merchant refund policy: (eligible_window_ledgers, max_refund_bps, excluded_tags)
    MerchantRefundPolicy(Address),
    /// Policy version snapshot at refund request time (#320)
    RefundPolicySnapshot(u32),

    // --- Feature: Configurable Abuse Score Decay (#355) ---
    /// Decay period in ledgers (e.g. 10_000 ≈ 14 hours at 5s/ledger). Default: 10_000.
    AbuseScoreDecayPeriodLedgers,
    /// Decay factor in basis points per period (e.g. 5000 = halve every period). Default: 5000.
    AbuseScoreDecayFactorBps,

    // --- Feature: Evidence Hash Anchoring (#365) ---
    /// On-chain SHA-256 content hash anchor per (refund_id, submitter) (#365)
    EvidenceHash(u32, Address),
    /// Ordered history of counter-offer rounds for a refund (Vec<CounterOffer>)
    CounterOfferHistory(u32),

    // --- Feature: Merchant Restocking Fee ---
    /// Admin-set cap on any merchant restocking fee, in basis points.
    MaxRestockingFeeBps,
    /// Merchant default restocking fee in basis points.
    MerchantDefaultRestockingFee(Address),
    /// Merchant restocking fee in basis points for a specific reason code.
    MerchantReasonRestockingFee(Address, u32),

    // --- Feature: Product Recall Events ---
    /// Monotonic counter for recall IDs.
    RecallCounter,
    /// Recall record keyed by recall ID.
    Recall(u32),
    /// Whether a payment has been claimed under a recall: (recall_id, payment_id) → bool.
    RecallClaimed(u32, u32),

    // --- Feature: Alternate Refund Destination ---
    /// Whether a merchant accepts customer-designated refund destinations (default true).
    AllowAlternateDestination(Address),

    // --- Feature: Merchant Refund SLA Tracking (#583) ---
    /// Per-merchant refund SLA running sums.
    MerchantRefundSLA(Address),

    // --- Feature: Per-Reason-Code Auto-Approve Rules (#1172) ---
    /// Merchant auto-approve ceiling for a specific reason code:
    /// (merchant, reason_code) → max_amount. Checked before the global
    /// `AutoApproveThreshold`; 0 means "always review this reason".
    ReasonAutoApprove(Address, u32),

    // --- Feature: Line-Item Refunds ---
    /// Vec<u32> of invoice line-item indices already refunded for a payment.
    RefundedLineItems(u32),
    /// Vec<u32> of invoice line-item indices covered by a refund.
    RefundLineItems(u32),

    // --- Feature: SLA Penalty ---
    /// Admin-configured SLA penalty in basis points.
    SlaPenaltyBps,
    /// SLA penalty paid out for a refund.
    RefundSlaPenaltyPaid(u32),

    // --- Feature: Trusted-Customer Fast Lane ---
    /// Admin-configured eligibility criteria for the fast lane (absent = disabled).
    FastLaneCriteria,
    /// Merchant opt-in: largest refund amount the fast lane may auto-approve
    /// for this merchant (absent = merchant has not opted in).
    FastLaneMaxAmount(Address),

    // --- Feature: Cross-Contract Reputation Registry (#1191) ---
    /// Address of the reputation registry that abuse score changes are
    /// reported to. Absent = reporting disabled.
    ReputationRegistry,

    // --- Feature: Merchant Reserve Lock During Appeal ---
    /// Total canonical reserve currently locked for pending appeals, per merchant.
    MerchantReserveLocked(Address),
    /// Reserve amount locked for one refund's pending appeal.
    AppealLockedAmount(u32),
}

#[derive(Clone)]
#[contracttype]
pub enum DataKey3 {
    /// #1174: Max amount a delegate may approve: (merchant, delegate) → i128.
    /// Absent = uncapped.
    DelegateApproveCap(Address, Address),
    /// #1176: Amount drawn from the merchant reserve when a refund was approved.
    ApprovalReserveDraw(u32),
    /// #1176: Reason hash recorded when an approval was revoked.
    ApprovalRevocation(u32),
    /// #1176: Admin-configured approval revocation window in seconds.
    RevokeApprovalWindow,
    /// #1177: Installment plan for a refund.
    InstallmentPlan(u32),
    /// Instance: global `ahjoor-pause-registry` consulted by `require_not_paused`.
    PauseRegistry,
    /// #1170: Swap router used to pay refunds in a customer-preferred token.
    SwapRouter,
    /// #1170: Admin-configured max slippage (bps) tolerated on refund swaps.
    RefundSwapMaxSlippageBps,
    /// #1170: Token the customer asked to be refunded in.
    RefundPreferredToken(u32),
    /// #1170: What a processed refund actually paid the customer.
    RefundPayout(u32),
    /// #1278: Merchant-wide opt-in: expired store credit converts to a token refund.
    StoreCreditConversionDefault(Address),
    /// #1278: Per-voucher opt-in keyed by (merchant, customer).
    StoreCreditConversionOptIn(Address, Address),
    /// Optional `ahjoor-treasury` address; when set, refund processing fees go here (#1274)
    Treasury,
    /// #1283: Max total a delegate may approve in a rolling 24h window: (merchant, delegate) → i128.
    /// Absent = no daily cap.
    DelegateDailyCap(Address, Address),
    /// #1283: Delegate approvals inside the rolling window: (merchant, delegate) → Vec<(ledger timestamp, amount)>.
    DelegateDailyApprovals(Address, Address),
    /// #1277: Customer evidence items a merchant requires before approving a
    /// refund with the given reason code: (merchant, reason_code) → count.
    /// Absent = no evidence required.
    EvidenceRequirement(Address, u32),
    /// #1277: Evidence hashes the customer submitted for a refund.
    CustomerEvidence(u32),
    /// #1282: Admin-configured appeal fee: (token, amount). Absent or amount 0 = no fee.
    AppealFee,
    /// #1282: Appeal fee paid for one refund: (token, amount). Removed once the appeal is resolved.
    AppealFeePaid(u32),
    /// #1280: Shipping amount charged on a payment, recorded by its merchant.
    PaymentShippingAmount(u32),
    /// #1280: Merchant policy: shipping on its payments is non-refundable.
    ShippingNonRefundable(Address),
}

/// Quote for refunding part of a payment, with merchant-withheld shipping excluded.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RefundQuote {
    /// Amount the customer asked to refund.
    pub requested_amount: i128,
    /// Shipping amount recorded on the payment (0 if none).
    pub shipping_amount: i128,
    /// Shipping withheld from refunds by the merchant policy (0 if refundable).
    pub shipping_excluded: i128,
    /// Maximum still refundable: payment amount minus excluded shipping and prior refunds.
    pub refundable_remaining: i128,
    /// Amount a refund request for `requested_amount` would be capped to.
    pub quoted_amount: i128,
}

/// #1283: Typed errors returned by the refund contract.
/// Code 4009 sits in the refund range (4000–4099) of the `ahjoor-errors` registry.
#[contracterror]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RefundError {
    /// A delegate's approvals in the rolling 24h window would exceed its daily cap.
    DelegateDailyCapExceeded = 4009,
}

/// #1283: Length of the rolling window over which a delegate's daily cap applies.
const DELEGATE_DAILY_WINDOW_SECONDS: u64 = 86_400;

/// #1170: Record of what a processed refund actually paid the customer.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RefundPayout {
    /// Token delivered to the recipient.
    pub token: Address,
    /// Amount delivered to the recipient, in `token` units.
    pub amount: i128,
    /// True when the payout was swapped into the customer's preferred token.
    pub swapped: bool,
}

/// #1170: Default max slippage on refund swaps (1%).
const DEFAULT_REFUND_SWAP_MAX_SLIPPAGE_BPS: u32 = 100;

// ---------------------------------------------------------------------------
// #1170: Swap router interface used to pay refunds in a preferred token.
//
// `quote` returns the expected output for `amount_in`. `swap` pulls
// `amount_in` of `token_in` from `sender` via `transfer_from` (this contract
// grants the router a one-ledger allowance first), delivers at least
// `min_amount_out` of `token_out` to `recipient`, and must revert otherwise.
// ---------------------------------------------------------------------------
mod swap_router {
    use soroban_sdk::{contractclient, Address, Env};

    #[allow(dead_code)]
    #[contractclient(name = "SwapRouterClient")]
    pub trait SwapRouterInterface {
        fn quote(env: Env, token_in: Address, token_out: Address, amount_in: i128) -> i128;
        fn swap(
            env: Env,
            sender: Address,
            token_in: Address,
            token_out: Address,
            amount_in: i128,
            min_amount_out: i128,
            recipient: Address,
        ) -> i128;
    }
}

/// #1174: A delegate and its optional approval cap.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DelegateLimit {
    pub delegate: Address,
    /// None = no cap (may approve any amount).
    pub max_approve_amount: Option<i128>,
}

/// #1177: Merchant-proposed installment plan for a large refund.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InstallmentPlan {
    pub refund_id: u32,
    pub total_amount: i128,
    pub installment_amount: i128,
    pub installment_count: u32,
    pub interval_seconds: u64,
    pub paid_count: u32,
    pub paid_amount: i128,
    pub remaining_amount: i128,
    /// Timestamp by which the next installment must be paid (0 until accepted).
    pub next_due_at: u64,
    pub accepted: bool,
    pub escalated: bool,
}

/// #1176: Default window (seconds) after approval during which a merchant may revoke it.
const DEFAULT_REVOKE_APPROVAL_WINDOW_SECONDS: u64 = 3_600;
/// #1177: Bounds on number of installments.
const MIN_INSTALLMENTS: u32 = 2;
const MAX_INSTALLMENTS: u32 = 12;

mod events;
mod refund_multisig;
mod reputation;

/// Merchant refund policy for on-chain validation (#320)
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RefundPolicy {
    /// Ledgers within which a refund can be requested
    pub eligible_window_ledgers: u32,
    /// Maximum refund amount as basis points (0-10000)
    pub max_refund_bps: u32,
    /// Payment tags that are excluded from refunds (empty = none excluded)
    pub excluded_tags: Vec<Symbol>,
}

/// Refund policy as exported to customers, including the merchant's
/// restocking fee configuration so it is visible before requesting a refund.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExportedRefundPolicy {
    /// Ledgers within which a refund can be requested
    pub eligible_window_ledgers: u32,
    /// Maximum refund amount as basis points (0-10000)
    pub max_refund_bps: u32,
    /// Payment tags that are excluded from refunds (empty = none excluded)
    pub excluded_tags: Vec<Symbol>,
    /// Merchant default restocking fee in basis points (0 = none).
    pub default_restocking_fee_bps: u32,
    /// Reason-specific restocking fees: reason_code → fee in basis points.
    pub restocking_fee_by_reason: Map<u32, u32>,
}

/// A merchant-declared product recall covering a set of settled payments.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Recall {
    pub recall_id: u32,
    pub merchant: Address,
    pub recall_id_hash: BytesN<32>,
    /// payment_id → refund amount claimable for that payment.
    pub claim_amounts: Map<u32, i128>,
    pub refund_bps: u32,
    pub claim_deadline: u64,
    pub token: Address,
    /// Total reserve locked to cover the recall.
    pub locked_amount: i128,
    /// Total amount paid out to customers so far.
    pub claimed_amount: i128,
    pub declared_at: u64,
    pub closed: bool,
}

/// #1171: Upper bound for `sla_penalty_bps` (10% of the refund amount).
pub const MAX_SLA_PENALTY_BPS: u32 = 1_000;

/// #1180: Invoice line item, mirroring the payments contract's `LineItem`.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InvoiceLineItem {
    pub description: Symbol,
    pub quantity: u32,
    pub unit_price: i128,
}

/// #1180: Proof against the payment's committed invoice hash: the full invoice
/// preimage, re-hashed exactly as the payments contract committed it.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InvoiceProof {
    pub line_items: Vec<InvoiceLineItem>,
    pub tax_bps: u32,
    pub currency_label: Symbol,
}

/// Highest valid refund reason code (codes are 0-4).
const MAX_REASON_CODE: u32 = 4;

/// #1277: Upper bound on evidence items a merchant can require per reason code,
/// and on the items a customer can attach to one refund.
const MAX_EVIDENCE_ITEMS: u32 = 10;

/// Default cap on merchant restocking fees: 2_000 bps = 20%.
const DEFAULT_MAX_RESTOCKING_FEE_BPS: u32 = 2_000;

/// Counter-offer record stored during negotiation.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CounterOffer {
    pub amount: i128,
    pub offered_at: u64,
    pub expiry: u64,
}

const DEFAULT_COUNTER_OFFER_EXPIRY_SECONDS: u64 = 48 * 60 * 60; // 48 hours
/// Default on expiry: accept the original refund amount
const DEFAULT_COUNTER_OFFER_ACCEPT_ON_EXPIRY: bool = true;

const DEFAULT_MAX_BATCH_SIZE: u32 = 20;

/// Default abuse block duration: ~30 days at ~5s/ledger = 518_400 ledgers
const DEFAULT_BLOCK_DURATION_LEDGERS: u64 = 518_400;

/// Default rapid submission window: ~1 hour = 720 ledgers
const DEFAULT_RAPID_SUBMISSION_WINDOW_LEDGERS: u32 = 720;

/// Default primary review deadline: ~3 days = 51_840 ledgers
const DEFAULT_PRIMARY_REVIEW_DEADLINE_LEDGERS: u32 = 51_840;

/// Default senior review deadline: ~2 days = 34_560 ledgers
const DEFAULT_SENIOR_REVIEW_DEADLINE_LEDGERS: u32 = 34_560;

/// Per-customer abuse score record stored in persistent storage.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RefundAbuseRecord {
    pub total_requests: u32,
    pub denied_count: u32,
    pub auto_denied_count: u32,
    pub rapid_submission_count: u32,
    pub abuse_score: u32,
    /// Ledger until which the customer is blocked (0 = not blocked).
    pub blocked_until_ledger: u64,
    /// Ledger of the last score increment (for decay calculation).
    pub last_increment_ledger: u64,
    /// Ledger of the last refund submission (for rapid-submission detection).
    pub last_submission_ledger: u32,
}

/// Eligibility criteria for the trusted-customer refund fast lane.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FastLaneCriteria {
    /// Completed payments (made by the customer) required to qualify.
    pub min_completed_payments: u32,
    /// Highest fraud score (inclusive) a qualifying customer may have.
    pub max_fraud_score: u32,
}

/// #276: Evidence submitted by merchant for a refund dispute.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RefundEvidence {
    pub evidence_hashes: Vec<BytesN<32>>,
    pub statement_hash: BytesN<32>,
    pub submitted_at_ledger: u32,
}

/// Store-credit voucher record issued as an alternative to token refund.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoreCredit {
    /// Refund ID that originated this credit.
    pub refund_id: u32,
    /// Merchant the credit is redeemable against.
    pub merchant: Address,
    /// Customer who holds the credit.
    pub customer: Address,
    /// Remaining credit balance (decremented on partial redemption).
    pub credit_amount: i128,
    /// Ledger sequence after which the credit is expired.
    pub expiry_ledger: u64,
    /// Whether the one-time expiry extension has been used.
    pub extension_used: bool,
}

/// Default max bonus BPS: 1000 = 10% above refund amount.
const DEFAULT_MAX_VOUCHER_BONUS_BPS: u32 = 1_000;

/// Result of a batch refund operation (#217).
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BatchRefundResult {
    pub processed: Vec<u32>,
    pub skipped: Vec<u32>,
}

/// Combined reserve balance view across both parallel reserve subsystems (#579).
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReserveSummary {
    pub merchant: Address,
    /// Legacy (#274) reserve balance held under `DataKey::MerchantReserve`.
    pub legacy_reserve_balance: i128,
    /// Canonical (#334) reserve balance held under `DataKey2::MerchantReserveBalance`.
    pub merchant_reserve_balance: i128,
    /// Sum of both subsystems' balances.
    pub total_reserve_balance: i128,
}

/// Optional extended configuration for `initialize`.
/// Groups the extra parameters that would otherwise exceed Soroban's 10-parameter limit.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RefundInitConfig {
    pub escrow_contract: Option<Address>,
    pub refund_fee_bps: u32,
    pub fee_recipient: Option<Address>,
    pub auto_reject_window_seconds: u64,
    pub appeal_window_seconds: u64,
    pub refund_tiers: Option<Vec<(u64, u32)>>,
    pub refund_cooldown_seconds: u64,
    pub customer_cancel_window_seconds: u64,
}

#[contract]
pub struct AhjoorRefundContract;

#[contractimpl]
impl AhjoorRefundContract {
    /// Initialize the refund contract.
    /// `config` bundles optional extended settings to stay within Soroban's 10-parameter limit.
    /// Pass `None` for `config` to use all defaults (zero fees, no cooldown, etc.).
    pub fn initialize(
        env: Env,
        admin: Address,
        payment_contract: Address,
        dispute_window: u64,
        config: Option<RefundInitConfig>,
    ) {
        let cfg = config.unwrap_or(RefundInitConfig {
            escrow_contract: None,
            refund_fee_bps: 0,
            fee_recipient: None,
            auto_reject_window_seconds: 0,
            appeal_window_seconds: 0,
            refund_tiers: None,
            refund_cooldown_seconds: 0,
            customer_cancel_window_seconds: 0,
        });
        let escrow_contract = cfg.escrow_contract;
        let refund_fee_bps = cfg.refund_fee_bps;
        let fee_recipient = cfg.fee_recipient;
        let auto_reject_window_seconds = cfg.auto_reject_window_seconds;
        let appeal_window_seconds = cfg.appeal_window_seconds;
        let refund_tiers = cfg.refund_tiers;
        let refund_cooldown_seconds = cfg.refund_cooldown_seconds;
        let customer_cancel_window_seconds = cfg.customer_cancel_window_seconds;
        if env.storage().instance().has(&DataKey::Admin) {
            panic!("Already initialized");
        }

        // Validate fee cap (max 200 bps = 2%)
        if refund_fee_bps > 200 {
            panic!("Refund fee cannot exceed 200 basis points (2%)");
        }

        // #582: Enforce a minimum dispute window so auto_approve_refund cannot
        // become immediately callable.
        if dispute_window < MIN_DISPUTE_WINDOW_SECONDS {
            panic!("DisputeWindowBelowMinimum");
        }

        env.storage().instance().set(&DataKey::Admin, &admin);
        env.storage().instance().set(&DataKey::RefundCounter, &0u32);
        env.storage()
            .instance()
            .set(&DataKey::ContractVersion, &1u32);
        env.storage()
            .instance()
            .set(&DataKey::PaymentContractAddress, &payment_contract);
        env.storage()
            .instance()
            .set(&DataKey::DisputeWindow, &dispute_window);

        // Issue #162: Store escrow contract address
        if let Some(escrow_addr) = escrow_contract {
            env.storage()
                .instance()
                .set(&DataKey::EscrowContractAddress, &escrow_addr);
        }

        // Issue #160: Store fee configuration
        env.storage()
            .instance()
            .set(&DataKey::RefundFeeBps, &refund_fee_bps);
        if let Some(recipient) = fee_recipient {
            env.storage()
                .instance()
                .set(&DataKey::FeeRecipient, &recipient);
        }

        let tiers = refund_tiers.unwrap_or(Vec::new(&env));
        Self::validate_refund_tiers(&tiers);
        env.storage().instance().set(&DataKey::RefundTiers, &tiers);

        // Issue #161: Initialize global stats
        let initial_stats = RefundStats {
            total_requested: 0,
            total_approved: 0,
            total_rejected: 0,
            total_processed: 0,
            total_amount_refunded: 0,
        };
        env.storage()
            .instance()
            .set(&DataKey::GlobalRefundStats, &initial_stats);

        // Issue #163: Initialize empty whitelist
        let empty_whitelist: Vec<Address> = Vec::new(&env);
        env.storage()
            .persistent()
            .set(&DataKey::AutoApprovedMerchants, &empty_whitelist);

        // Issue #158: Store auto-reject window (default 30 days = 2_592_000s)
        let effective_auto_reject = if auto_reject_window_seconds == 0 {
            2_592_000u64
        } else {
            auto_reject_window_seconds
        };
        env.storage()
            .instance()
            .set(&DataKey::AutoRejectWindow, &effective_auto_reject);

        // Issue #159: Store appeal window
        env.storage()
            .instance()
            .set(&DataKey::AppealWindow, &appeal_window_seconds);

        // Issue #164: Initialize empty pending refund queue
        let empty_queue: Vec<u32> = Vec::new(&env);
        env.storage()
            .persistent()
            .set(&DataKey::PendingRefundQueue, &empty_queue);

        // Issue #166: Store per-customer cooldown period (0 = no cooldown)
        env.storage()
            .instance()
            .set(&DataKey::RefundCooldown, &refund_cooldown_seconds);

        // Issue #168: Store customer cancel window
        env.storage().instance().set(
            &DataKey::CustomerCancelWindow,
            &customer_cancel_window_seconds,
        );

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Request a refund linked to an existing completed payment.
    /// Cross-contract validates: payment exists, status is Completed, merchant matches,
    /// and refund amount does not exceed the original payment amount (#64).
    /// If merchant is whitelisted, auto-approves immediately (Issue #163).
    /// `reason_code`: 0=Defective, 1=NotDelivered, 2=DuplicateCharge, 3=Unauthorized, 4=Other (#157).
    /// Returns the refund ID.
    pub fn request_refund(
        env: Env,
        customer: Address,
        payment_id: u32,
        amount: i128,
        reason: String,
        reason_code: u32,
    ) -> u32 {
        Self::request_refund_internal(
            env, customer, payment_id, amount, reason, reason_code, None, None, None,
        )
    }

    /// #1281: Like `request_refund`, but the amount is the unused, prorated part of
    /// a cancelled subscription's last paid period, computed by the payments
    /// contract from the recorded cancellation time. Only the subscriber may
    /// request it. `payment_id` is the refund target, validated as in `request_refund`.
    pub fn request_prorated_refund(
        env: Env,
        customer: Address,
        payment_id: u32,
        subscription_id: u32,
        reason: String,
        reason_code: u32,
    ) -> u32 {
        customer.require_auth();

        let payment_contract_addr: Address = env
            .storage()
            .instance()
            .get(&DataKey::PaymentContractAddress)
            .expect("Payment contract not configured");
        let payment_client =
            payment_contract::PaymentContractClient::new(&env, &payment_contract_addr);
        let (subscriber, amount) =
            payment_client.get_subscription_prorated_refund(&subscription_id);

        if subscriber != customer {
            panic!("Only the subscriber can request a prorated refund");
        }
        if amount <= 0 {
            panic!("No unused subscription period to refund");
        }

        Self::request_refund_internal(
            env, customer, payment_id, amount, reason, reason_code, None, None, None,
        )
    }

    /// #1170: Like `request_refund`, but the customer asks to be refunded in
    /// `preferred_token` (e.g. a stablecoin) instead of the payment token.
    ///
    /// `preferred_token` must pass the token whitelist check and, when a
    /// whitelist is configured, the (payment token, preferred token) swap
    /// pair must be allowlisted. A swap router must be configured. At
    /// processing time the refund is swapped through the router with a
    /// slippage guard; if the swap cannot be performed the customer is
    /// refunded in the original token instead. Passing the payment token
    /// itself is the same as calling `request_refund`.
    pub fn request_refund_in_token(
        env: Env,
        customer: Address,
        payment_id: u32,
        amount: i128,
        reason: String,
        reason_code: u32,
        preferred_token: Address,
    ) -> u32 {
        Self::request_refund_internal(
            env,
            customer,
            payment_id,
            amount,
            reason,
            reason_code,
            None,
            None,
            Some(preferred_token),
        )
    }

    /// #1180: Like `request_refund`, but scoped to specific invoice line items.
    /// `proof` must hash to the invoice committed by the payments contract;
    /// `amount` may not exceed the selected items' total (tax included), and
    /// a line item can only ever be claimed by one refund.
    pub fn request_refund_for_items(
        env: Env,
        customer: Address,
        payment_id: u32,
        amount: i128,
        reason: String,
        reason_code: u32,
        line_item_indices: Vec<u32>,
        proof: InvoiceProof,
    ) -> u32 {
        Self::request_refund_internal(
            env,
            customer,
            payment_id,
            amount,
            reason,
            reason_code,
            None,
            Some((line_item_indices, proof)),
            None,
        )
    }

    /// #1180: Line-item indices already claimed for `payment_id`.
    pub fn get_refunded_line_items(env: Env, payment_id: u32) -> Vec<u32> {
        env.storage()
            .persistent()
            .get(&DataKey2::RefundedLineItems(payment_id))
            .unwrap_or_else(|| Vec::new(&env))
    }

    /// #1180: Line-item indices covered by `refund_id` (empty for amount-only refunds).
    pub fn get_refund_line_items(env: Env, refund_id: u32) -> Vec<u32> {
        env.storage()
            .persistent()
            .get(&DataKey2::RefundLineItems(refund_id))
            .unwrap_or_else(|| Vec::new(&env))
    }

    /// Like `request_refund`, but the refund (and any store credit) goes to
    /// `destination` instead of the paying address, e.g. when the customer
    /// has lost access to that wallet. Only the original payer may request
    /// this, and only for merchants that have not opted out via
    /// `set_allow_alternate_destination`. The destination is stored on the
    /// refund record so the merchant sees it before approving.
    pub fn request_refund_to(
        env: Env,
        customer: Address,
        payment_id: u32,
        amount: i128,
        reason: String,
        reason_code: u32,
        destination: Address,
    ) -> u32 {
        Self::request_refund_internal(
            env,
            customer,
            payment_id,
            amount,
            reason,
            reason_code,
            Some(destination),
            None,
            None,
        )
    }

    /// Merchant opts in (`true`, the default) or out of refunds being
    /// redirected to a customer-designated destination.
    pub fn set_allow_alternate_destination(env: Env, merchant: Address, allow: bool) {
        Self::require_not_paused(&env);
        merchant.require_auth();
        env.storage()
            .instance()
            .set(&DataKey2::AllowAlternateDestination(merchant.clone()), &allow);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        events::emit_alternate_destination_policy_set(&env, merchant, allow);
    }

    pub fn get_allow_alternate_destination(env: Env, merchant: Address) -> bool {
        env.storage()
            .instance()
            .get(&DataKey2::AllowAlternateDestination(merchant))
            .unwrap_or(true)
    }

    fn request_refund_internal(
        env: Env,
        customer: Address,
        payment_id: u32,
        amount: i128,
        reason: String,
        reason_code: u32,
        destination: Option<Address>,
        line_items: Option<(Vec<u32>, InvoiceProof)>,
        preferred_token: Option<Address>,
    ) -> u32 {
        Self::require_not_paused(&env);
        customer.require_auth();

        if amount <= 0 {
            panic!("Refund amount must be positive");
        }

        // #157: Validate reason code (0-4)
        if reason_code > 4 {
            panic!("Invalid reason code: must be 0-4");
        }

        // #166: Enforce per-customer cooldown
        let cooldown: u64 = env
            .storage()
            .instance()
            .get(&DataKey::RefundCooldown)
            .unwrap_or(0);
        if cooldown > 0 {
            let last_request: u64 = env
                .storage()
                .temporary()
                .get(&DataKey::LastRefundRequest(customer.clone()))
                .unwrap_or(0);
            let now_ts = env.ledger().timestamp();
            if last_request > 0 && now_ts.saturating_sub(last_request) < cooldown {
                let next_eligible_at = last_request + cooldown;
                events::emit_refund_cooldown_active(&env, customer.clone(), next_eligible_at);
                panic!("RefundCooldownActive");
            }
        }

        // Fraud score check: block buyers at or above threshold
        if Self::is_buyer_blocked(&env, &customer) {
            let score = Self::get_fraud_score(env.clone(), customer.clone());
            let threshold = Self::get_fraud_score_block_threshold(env.clone());
            panic!(
                "BuyerBlockedForFraud: score={}, threshold={}",
                score, threshold
            );
        }

        // Abuse score check: block customers with active abuse block or threshold exceeded
        Self::check_abuse_block(&env, &customer);

        // --- Cross-contract validation (#64) ---
        let payment_contract_addr: Address = env
            .storage()
            .instance()
            .get(&DataKey::PaymentContractAddress)
            .expect("Payment contract not configured");

        let payment_client =
            payment_contract::PaymentContractClient::new(&env, &payment_contract_addr);
        let payment = payment_client
            .try_get_payment(&payment_id)
            .unwrap_or_else(|_| panic!("PaymentContractError: payment not found"))
            .unwrap_or_else(|_| panic!("PaymentContractError: payment not found"));

        // Validate payment status is Completed
        if payment.status != payment_contract::PaymentStatus::Completed {
            panic!("PaymentContractError: payment is not completed");
        }

        // Validate merchant matches the payment's merchant
        // (customer is the one requesting, merchant is cached for audit)
        let merchant = payment.merchant.clone();

        let destination = match destination {
            Some(dest) => {
                if payment.customer != customer {
                    panic!("OnlyOriginalPayerCanRedirect");
                }
                if !Self::get_allow_alternate_destination(env.clone(), merchant.clone()) {
                    panic!("AlternateDestinationNotAllowed");
                }
                if dest == env.current_contract_address() {
                    panic!("InvalidRefundDestination");
                }
                if dest == customer {
                    None
                } else {
                    Some(dest)
                }
            }
            None => None,
        };

        // #1180: Validate requested line items against the committed invoice.
        let line_item_indices: Option<Vec<u32>> = match &line_items {
            Some((indices, proof)) => {
                Self::validate_line_items(
                    &env,
                    &payment_client,
                    payment_id,
                    indices,
                    proof,
                    amount,
                );
                Some(indices.clone())
            }
            None => None,
        };

        // Validate refund amount does not exceed original payment amount
        let already_refunded: i128 = env
            .storage()
            .persistent()
            .get(&DataKey::RefundedAmount(payment_id))
            .unwrap_or(0);

        let mut effective_amount = amount;
        let tiers = Self::get_refund_tiers(env.clone());
        let mut applied_tier_bps: Option<u32> = None;
        let mut tier_max_refundable: Option<i128> = None;

        if !tiers.is_empty() {
            let elapsed = env.ledger().timestamp().saturating_sub(payment.created_at);
            let mut matched = false;
            for i in 0..tiers.len() {
                let (max_seconds, tier_bps) = tiers.get(i).unwrap();
                if elapsed <= max_seconds {
                    matched = true;
                    let absolute_cap = (payment.amount as u128 * tier_bps as u128 / 10_000) as i128;
                    let remaining_under_tier = absolute_cap.saturating_sub(already_refunded);
                    if remaining_under_tier <= 0 {
                        panic!("ExceedsRefundableAmount");
                    }
                    effective_amount = if amount > remaining_under_tier {
                        remaining_under_tier
                    } else {
                        amount
                    };
                    applied_tier_bps = Some(tier_bps);
                    tier_max_refundable = Some(remaining_under_tier);
                    break;
                }
            }

            if !matched {
                panic!("RefundWindowExpired");
            }
        }

        // Shipping the merchant policy withholds is never refundable: cap the
        // refund at the ceiling that excludes it (no-op when nothing is excluded).
        let shipping_excluded = Self::shipping_excluded(&env, &merchant, payment_id);
        let refundable_ceiling = payment.amount - shipping_excluded;
        if effective_amount + already_refunded > refundable_ceiling {
            let remaining = refundable_ceiling - already_refunded;
            if shipping_excluded == 0 || remaining <= 0 {
                panic!("ExceedsRefundableAmount");
            }
            effective_amount = remaining;
        }
        let policy = Self::refund_policy_for(&env, &merchant);
        Self::enforce_refund_policy(
            &env,
            &policy,
            payment.created_at,
            effective_amount,
            payment.amount,
            &payment.tags,
        );

        // Cache validated payment data — token comes from the payment record
        let token = payment.token.clone();

        // Token whitelist validation
        Self::require_token_allowed(&env, &token);

        // #1170: Validate the customer's preferred payout token, if any.
        let preferred_token = match preferred_token {
            Some(preferred) if preferred == token => None,
            Some(preferred) => {
                Self::require_preferred_token_swappable(&env, &token, &preferred);
                Some(preferred)
            }
            None => None,
        };

        // Escrow funds to this contract so approved refunds can be processed.
        let client = token::Client::new(&env, &token);
        client.transfer(
            &customer,
            &env.current_contract_address(),
            &effective_amount,
        );

        let refund_id = Self::next_refund_id(&env);

        let is_whitelisted = Self::is_merchant_auto_approved(&env, &merchant);

        // #1275: When a registry minimum is configured, the customer's combined
        // reputation must meet it for the rule-based paths below. The explicit
        // merchant whitelist is not affected.
        let meets_reputation = reputation::meets_min_combined_score(&env, &customer);

        // #1172: A per-reason-code rule, when the merchant has configured one,
        // takes precedence over the global threshold. The fraud score cap
        // still applies to rule-based approvals.
        let reason_rule_max: Option<i128> = if !is_whitelisted {
            Self::reason_auto_approve_rule(&env, &merchant, reason_code)
        } else {
            None
        };
        let is_reason_rule_auto_approved = match reason_rule_max {
            Some(max_amount) => {
                max_amount > 0
                    && effective_amount <= max_amount
                    && Self::is_below_auto_approve_fraud_cap(&env, &customer)
                    && meets_reputation
            }
            None => false,
        };

        // #228: Check amount-based auto-approval threshold (only when no
        // reason-specific rule matched the request's reason code).
        let is_threshold_auto_approved = if !is_whitelisted && reason_rule_max.is_none() {
            let threshold: i128 = env
                .storage()
                .instance()
                .get(&DataKey::AutoApproveThreshold(merchant.clone()))
                .unwrap_or(0);
            threshold > 0
                && effective_amount <= threshold
                && Self::is_below_auto_approve_fraud_cap(&env, &customer)
                && meets_reputation
        } else {
            false
        };

        // Trusted-customer fast lane: only for merchants that opted in, when no
        // reason-specific rule governs the request and no other path approved it.
        let is_fast_lane_auto_approved = if !is_whitelisted
            && !is_threshold_auto_approved
            && reason_rule_max.is_none()
        {
            match Self::fast_lane_max_amount(&env, &merchant) {
                Some(max_amount) => {
                    effective_amount <= max_amount
                        && meets_reputation
                        && Self::is_fast_lane_customer(env.clone(), customer.clone())
                }
                None => false,
            }
        } else {
            false
        };

        // #1277: No evidence can exist yet at request time, so a reason code that
        // requires evidence is never auto-approved here; it goes to review.
        let evidence_required = Self::required_evidence_count(&env, &merchant, reason_code) > 0;
        let is_auto_approved = !evidence_required
            && (is_whitelisted
                || is_reason_rule_auto_approved
                || is_threshold_auto_approved
                || is_fast_lane_auto_approved);

        let initial_status = if is_auto_approved {
            RefundStatus::Approved
        } else {
            RefundStatus::Requested
        };

        let auto_source = if evidence_required {
            None
        } else if is_whitelisted {
            Some(String::from_str(&env, "whitelist"))
        } else if is_reason_rule_auto_approved {
            Some(String::from_str(&env, "reason_rule"))
        } else if is_threshold_auto_approved {
            Some(String::from_str(&env, "threshold"))
        } else if is_fast_lane_auto_approved {
            Some(String::from_str(&env, "fast_lane"))
        } else {
            None
        };

        let now = env.ledger().timestamp();
        let merchant_response_window: u32 = env
            .storage()
            .instance()
            .get(&DataKey::MerchantResponseWindow)
            .unwrap_or(0);
        let merch_response_deadline = env.ledger().sequence() + merchant_response_window;
        let auto_deadline_window: u32 = env
            .storage()
            .instance()
            .get(&DataKey2::MerchantResponseDeadlineLedgers)
            .unwrap_or(0);

        let primary_review_window: u32 = env
            .storage()
            .instance()
            .get(&DataKey2::PrimaryReviewDeadlineLedgers)
            .unwrap_or(DEFAULT_PRIMARY_REVIEW_DEADLINE_LEDGERS);
        let primary_review_deadline_ledger = if is_auto_approved {
            0
        } else {
            env.ledger().sequence() + primary_review_window
        };

        // Abuse score: record submission ledger and detect rapid submissions
        let current_seq = env.ledger().sequence();
        let rapid_window: u32 = env
            .storage()
            .instance()
            .get(&DataKey2::RapidSubmissionWindowLedgers)
            .unwrap_or(DEFAULT_RAPID_SUBMISSION_WINDOW_LEDGERS);
        Self::update_abuse_on_request(&env, &customer, current_seq, rapid_window);

        let refund = Refund {
            id: refund_id,
            payment_id,
            customer: customer.clone(),
            merchant: merchant.clone(),
            amount: effective_amount,
            token: token.clone(),
            status: initial_status,
            reason,
            reason_code,
            requested_at: now,
            requested_ledger: env.ledger().sequence(),
            approved_at: if is_auto_approved { Some(now) } else { None },
            processed_at: None,
            rejected_at: None,
            auto_approved_source: auto_source,
            escrow_id: None,
            fee_amount: None,
            priority: Priority::Medium,
            merch_response_deadline: if is_auto_approved {
                0
            } else {
                merch_response_deadline
            },
            evidence_submitted: false,
            primary_review_deadline_ledger,
            senior_review_deadline_ledger: 0,
            origin_contract: None,
            auto_approval_deadline_ledger: if is_auto_approved {
                0
            } else {
                env.ledger().sequence() + auto_deadline_window
            },
            extension_requested: false,
            restocking_fee: 0,
            destination: destination.clone(),
        };
        env.storage()
            .persistent()
            .set(&DataKey::Refund(refund_id), &refund);
        env.storage()
            .persistent()
            .set(&DataKey2::RefundPolicySnapshot(refund_id), &policy);
        env.storage().persistent().set(
            &DataKey2::RefundMerchantDeadlineLedger(refund_id),
            &refund.auto_approval_deadline_ledger,
        );
        env.storage().persistent().extend_ttl(
            &DataKey::Refund(refund_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        Self::append_index(&env, &DataKey::CustomerRefunds(customer.clone()), refund_id);
        Self::append_index(&env, &DataKey::MerchantRefunds(merchant.clone()), refund_id);
        Self::append_index(&env, &DataKey::PaymentRefunds(payment_id), refund_id);

        // #1170: Remember the token the customer wants to be refunded in.
        if let Some(preferred) = preferred_token.clone() {
            let key = DataKey3::RefundPreferredToken(refund_id);
            env.storage().persistent().set(&key, &preferred);
            env.storage().persistent().extend_ttl(
                &key,
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );
        }

        // #1180: Claim the line items so they can never be refunded again.
        if let Some(indices) = line_item_indices {
            Self::record_line_items(&env, payment_id, refund_id, &indices);
        }

        // #157: Update reason code index and count
        Self::append_index(
            &env,
            &DataKey::ReasonCodeRefunds(merchant.clone(), reason_code),
            refund_id,
        );
        let count_key = DataKey::ReasonCodeCount(merchant.clone(), reason_code);
        let prev_count: u32 = env.storage().persistent().get(&count_key).unwrap_or(0);
        env.storage()
            .persistent()
            .set(&count_key, &(prev_count + 1));
        env.storage().persistent().extend_ttl(
            &count_key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        // #164: Add to pending queue only when not auto-approved
        if !is_auto_approved {
            Self::append_to_pending_queue(&env, refund_id);
        }

        Self::update_stats_on_request(&env, &merchant, effective_amount);

        // #583: Auto-approved requests are counted separately in SLA (not a missed deadline).
        if is_auto_approved {
            Self::record_sla_auto_approved(&env, &merchant, false);
        }

        // #166: Record this request timestamp in temporary storage (before customer is moved)
        if cooldown > 0 {
            let now_for_cooldown = env.ledger().timestamp();
            env.storage().temporary().set(
                &DataKey::LastRefundRequest(customer.clone()),
                &now_for_cooldown,
            );
            env.storage().temporary().extend_ttl(
                &DataKey::LastRefundRequest(customer.clone()),
                INSTANCE_BUMP_AMOUNT,
                INSTANCE_BUMP_AMOUNT,
            );
        }

        let customer_for_event = customer.clone();
        let customer_for_event_fast_lane = customer.clone();
        events::emit_refund_requested(
            &env,
            refund_id,
            customer,
            effective_amount,
            token.clone(),
            refund.reason,
        );
        events::emit_refund_reason_recorded(&env, refund_id, reason_code);
        if let Some(dest) = destination {
            events::emit_refund_destination_set(&env, refund_id, customer_for_event, dest);
        }
        if let Some(preferred) = preferred_token {
            events::emit_refund_preferred_token_set(&env, refund_id, token.clone(), preferred);
        }

        if let (Some(tier_bps), Some(max_refundable)) = (applied_tier_bps, tier_max_refundable) {
            events::emit_refund_tier_applied(&env, refund_id, tier_bps, max_refundable);
        }

        if is_whitelisted {
            events::emit_refund_auto_approved_whitelist(
                &env,
                refund_id,
                merchant.clone(),
                effective_amount,
            );
        }

        if is_reason_rule_auto_approved && !evidence_required {
            events::emit_refund_auto_approved_by_reason_rule(
                &env,
                refund_id,
                reason_code,
                effective_amount,
            );
        }

        if is_threshold_auto_approved {
            events::emit_refund_auto_approved_by_threshold(&env, refund_id, effective_amount);
        }

        if is_fast_lane_auto_approved {
            events::emit_refund_auto_approved_by_fast_lane(
                &env,
                refund_id,
                customer_for_event_fast_lane,
                effective_amount,
            );
        }

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);

        refund_id
    }

    /// Approve a refund request. Callable by admin or a delegate of the refund's merchant (#167).
    pub fn approve_refund(env: Env, admin: Address, refund_id: u32) {
        Self::require_not_paused(&env);
        admin.require_auth();

        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Not initialized");

        let mut refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");

        // #167: Allow admin OR a delegate of the refund's merchant.
        // #1174: The merchant itself may also approve (e.g. above a delegate's cap).
        let is_admin = admin == stored_admin;
        let is_merchant = !is_admin && admin == refund.merchant;
        let is_delegate = !is_admin
            && !is_merchant
            && Self::is_merchant_delegate(&env, &refund.merchant, &admin);

        if !is_admin && !is_merchant && !is_delegate {
            panic!("Only admin or merchant delegate can approve refunds");
        }

        if is_delegate {
            Self::enforce_delegate_cap(&env, &refund.merchant, &admin, refund.amount);
            Self::consume_delegate_daily_allowance(&env, &refund.merchant, &admin, refund.amount);
        }

        if refund.status != RefundStatus::Requested
            && refund.status != RefundStatus::EvidenceSubmitted
            && refund.status != RefundStatus::EvidencePeriodExpired
        {
            panic!("Refund is not in a state that can be approved");
        }

        // #276: Block adjudication during open evidence window
        if refund.status == RefundStatus::Requested
            && refund.merch_response_deadline > 0
            && env.ledger().sequence() < refund.merch_response_deadline
        {
            panic!("EvidenceWindowOpen: merchant evidence window has not elapsed");
        }

        // #276: Auto-advance to EvidencePeriodExpired if deadline passed without evidence
        if refund.status == RefundStatus::Requested
            && refund.merch_response_deadline > 0
            && env.ledger().sequence() >= refund.merch_response_deadline
        {
            refund.status = RefundStatus::EvidencePeriodExpired;
            events::emit_evidence_period_expired(&env, refund_id, refund.merchant.clone());
        }

        // #1284: Above the merchant's multisig threshold, a merchant key or delegate
        // only records its approval; the refund stays pending until enough approvers
        // have approved. Admin approvals are not gated.
        if !is_admin {
            if let Some(policy) =
                refund_multisig::policy_for_amount(&env, &refund.merchant, refund.amount)
            {
                if !refund_multisig::record_approval(&env, &policy, refund_id, &admin) {
                    Self::save_refund(&env, &refund);
                    return;
                }
            }
        }

        refund.status = RefundStatus::Approved;
        refund.approved_at = Some(env.ledger().timestamp());
        Self::apply_restocking_fee(&env, &mut refund);
        let net_amount = refund.amount - refund.restocking_fee;

        // #274: Draw from merchant reserve first
        let reserve_key = DataKey::MerchantReserve(refund.merchant.clone());
        let reserve_balance: i128 = env.storage().persistent().get(&reserve_key).unwrap_or(0);
        if reserve_balance > 0 {
            let draw = if reserve_balance >= net_amount {
                net_amount
            } else {
                reserve_balance
            };
            let new_reserve = reserve_balance - draw;
            env.storage().persistent().set(&reserve_key, &new_reserve);
            env.storage().persistent().extend_ttl(
                &reserve_key,
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );
            // Transfer drawn amount from contract to customer
            let client = token::Client::new(&env, &refund.token);
            client.transfer(&env.current_contract_address(), &Self::refund_recipient(&refund), &draw);
            events::emit_reserve_used_for_refund(&env, refund.merchant.clone(), refund_id, draw);
            // #1176: Funds already left the contract — approval can no longer be revoked.
            let draw_key = DataKey3::ApprovalReserveDraw(refund_id);
            env.storage().persistent().set(&draw_key, &draw);
            env.storage().persistent().extend_ttl(
                &draw_key,
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );
        }

        env.storage()
            .persistent()
            .set(&DataKey::Refund(refund_id), &refund);
        env.storage().persistent().extend_ttl(
            &DataKey::Refund(refund_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        // #583: Record merchant response time for SLA (non-auto-approved only).
        if refund.auto_approved_source.is_none() {
            Self::record_sla_response(&env, &refund.merchant, refund.requested_ledger);
        }

        // #164: Remove from pending queue
        Self::remove_from_pending_queue(&env, refund_id);

        // Update fraud score: decrement on approved refund
        Self::decrement_fraud_score(&env, &refund.customer);

        Self::update_stats_on_approve(&env, &refund.merchant);

        if is_delegate {
            events::emit_refund_approved_by_delegate(&env, refund_id, admin.clone());
        }
        events::emit_refund_approved(
            &env,
            refund_id,
            admin,
            refund.approved_at.unwrap(),
            refund.restocking_fee,
        );

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Reject a refund request. Callable by admin or a delegate of the refund's merchant (#167).
    pub fn reject_refund(env: Env, admin: Address, refund_id: u32, rejection_reason: String) {
        Self::require_not_paused(&env);
        admin.require_auth();

        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Not initialized");

        let mut refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");

        // #167: Allow admin OR a delegate of the refund's merchant
        let is_admin = admin == stored_admin;
        let is_delegate = !is_admin && Self::is_merchant_delegate(&env, &refund.merchant, &admin);

        if !is_admin && !is_delegate {
            panic!("Only admin or merchant delegate can reject refunds");
        }

        if refund.status != RefundStatus::Requested {
            panic!("Refund is not in requested status");
        }

        let now = env.ledger().timestamp();
        refund.status = RefundStatus::Rejected;
        refund.rejected_at = Some(now);

        env.storage()
            .persistent()
            .set(&DataKey::Refund(refund_id), &refund);
        env.storage().persistent().extend_ttl(
            &DataKey::Refund(refund_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        // #583: Record merchant response time for SLA (non-auto-approved only).
        if refund.auto_approved_source.is_none() {
            Self::record_sla_response(&env, &refund.merchant, refund.requested_ledger);
        }

        // #164: Remove from pending queue
        Self::remove_from_pending_queue(&env, refund_id);

        // Update fraud score: increment on rejected refund (+2 for admin, +1 for delegate)
        if is_admin {
            Self::increment_fraud_score(
                &env,
                &refund.customer,
                Symbol::new(&env, "admin_rejected"),
            );
        } else {
            Self::increment_fraud_score(&env, &refund.customer, Symbol::new(&env, "rejected"));
        }

        // Update abuse score on denial (+10)
        Self::increment_abuse_score(&env, &refund.customer, 10, false);

        Self::update_stats_on_reject(&env, &refund.merchant);

        events::emit_refund_rejected(&env, refund_id, admin, rejection_reason, now);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    pub fn process_refund(env: Env, admin: Address, refund_id: u32) {
        Self::require_not_paused(&env);
        admin.require_auth();

        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Not initialized");

        if admin != stored_admin {
            panic!("Only admin can process refunds");
        }

        Self::process_refund_internal(&env, refund_id);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Merchant initiates an immediate refund directly to customer.
    pub fn merchant_refund(
        env: Env,
        merchant: Address,
        payment_id: u32,
        amount: i128,
        reason_code: u32,
    ) -> u32 {
        Self::require_not_paused(&env);
        merchant.require_auth();

        if amount <= 0 {
            panic!("Refund amount must be positive");
        }
        // #1284: A merchant-initiated refund is paid out immediately, so it cannot
        // be used to bypass the merchant's multisig threshold.
        refund_multisig::require_below_threshold(&env, &merchant, amount);

        let payment_contract_addr: Address = env
            .storage()
            .instance()
            .get(&DataKey::PaymentContractAddress)
            .expect("Payment contract not configured");
        let payment_client =
            payment_contract::PaymentContractClient::new(&env, &payment_contract_addr);
        let payment = payment_client
            .try_get_payment(&payment_id)
            .unwrap_or_else(|_| panic!("PaymentContractError: payment not found"))
            .unwrap_or_else(|_| panic!("PaymentContractError: payment not found"));

        if payment.merchant != merchant {
            panic!("Only payment merchant can initiate refund");
        }

        if amount > payment.amount {
            panic!("ExceedsRefundableAmount");
        }

        let already_refunded: i128 = env
            .storage()
            .persistent()
            .get(&DataKey::RefundedAmount(payment_id))
            .unwrap_or(0);
        let remaining = payment.amount.saturating_sub(already_refunded);
        if amount > remaining {
            panic!("MerchantBalanceInsufficient");
        }

        // Token whitelist validation
        Self::require_token_allowed(&env, &payment.token);

        let token_client = token::Client::new(&env, &payment.token);
        token_client.transfer(&merchant, &payment.customer, &amount);

        let refund_id = Self::next_refund_id(&env);
        let now = env.ledger().timestamp();
        let refund = Refund {
            id: refund_id,
            payment_id,
            customer: payment.customer.clone(),
            merchant: merchant.clone(),
            amount,
            token: payment.token.clone(),
            status: RefundStatus::Processed,
            reason: String::from_str(&env, "merchant_initiated"),
            reason_code: 4, // "Other" — merchant-initiated
            requested_at: now,
            requested_ledger: env.ledger().sequence(),
            approved_at: Some(now),
            processed_at: Some(now),
            rejected_at: None,
            auto_approved_source: Some(String::from_str(&env, "merchant_direct")),
            escrow_id: None,
            fee_amount: None,
            priority: Priority::Medium,
            merch_response_deadline: 0,
            evidence_submitted: false,
            primary_review_deadline_ledger: 0,
            senior_review_deadline_ledger: 0,
            origin_contract: None,
            auto_approval_deadline_ledger: 0,
            extension_requested: false,
            restocking_fee: 0,
            destination: None,
        };

        env.storage()
            .persistent()
            .set(&DataKey::Refund(refund_id), &refund);
        env.storage().persistent().extend_ttl(
            &DataKey::Refund(refund_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        Self::append_index(
            &env,
            &DataKey::CustomerRefunds(payment.customer.clone()),
            refund_id,
        );
        Self::append_index(&env, &DataKey::MerchantRefunds(merchant.clone()), refund_id);
        Self::append_index(&env, &DataKey::PaymentRefunds(payment_id), refund_id);

        let new_total = already_refunded + amount;
        env.storage()
            .persistent()
            .set(&DataKey::RefundedAmount(payment_id), &new_total);
        env.storage().persistent().extend_ttl(
            &DataKey::RefundedAmount(payment_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        Self::update_stats_on_request(&env, &merchant, amount);
        Self::update_stats_on_process(&env, &merchant, amount);

        events::emit_merchant_initiated_refund(
            &env,
            refund_id,
            payment_id,
            merchant,
            amount,
            reason_code,
        );

        refund_id
    }

    /// Process up to 20 approved refunds atomically.
    pub fn bulk_process_refunds(env: Env, admin: Address, refund_ids: Vec<u32>) {
        Self::require_not_paused(&env);
        admin.require_auth();

        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Not initialized");
        if admin != stored_admin {
            panic!("Only admin can process refunds");
        }

        if refund_ids.is_empty() {
            panic!("Refund batch cannot be empty");
        }
        if refund_ids.len() > 20 {
            panic!("BatchTooLarge");
        }

        for i in 0..refund_ids.len() {
            let rid = refund_ids.get(i).unwrap();
            let refund: Refund = env
                .storage()
                .persistent()
                .get(&DataKey::Refund(rid))
                .expect("Refund not found");
            if refund.status != RefundStatus::Approved {
                panic!("Refund is not approved");
            }
        }

        let mut total_amount: i128 = 0;
        for i in 0..refund_ids.len() {
            let rid = refund_ids.get(i).unwrap();
            let refund: Refund = env
                .storage()
                .persistent()
                .get(&DataKey::Refund(rid))
                .expect("Refund not found");
            total_amount += refund.amount;
            Self::process_refund_internal(&env, rid);
        }

        events::emit_bulk_refund_processed(&env, refund_ids.len(), total_amount);
    }

    // -------------------------------------------------------------------------
    // Store-Credit Voucher Issuance (alternative refund settlement)
    // -------------------------------------------------------------------------

    /// Admin (or merchant delegate) approves a refund as a store-credit voucher instead of
    /// returning tokens. No token transfer occurs; a StoreCredit record is created.
    ///
    /// `credit_amount` may exceed the original refund amount by at most `MAX_VOUCHER_BONUS_BPS`
    /// basis points (admin-configurable, default 10%).
    pub fn approve_refund_as_voucher(
        env: Env,
        admin: Address,
        refund_id: u32,
        credit_amount: i128,
        expiry_ledger: u64,
    ) {
        Self::require_not_paused(&env);
        admin.require_auth();

        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Not initialized");

        let mut refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");

        // Allow admin OR a delegate of the refund's merchant
        let is_admin = admin == stored_admin;
        let is_delegate = !is_admin && Self::is_merchant_delegate(&env, &refund.merchant, &admin);

        if !is_admin && !is_delegate {
            panic!("Only admin or merchant delegate can approve refunds as voucher");
        }

        if is_delegate {
            Self::enforce_delegate_cap(&env, &refund.merchant, &admin, refund.amount);
            Self::consume_delegate_daily_allowance(&env, &refund.merchant, &admin, refund.amount);
        }

        if refund.status != RefundStatus::Requested
            && refund.status != RefundStatus::EvidenceSubmitted
            && refund.status != RefundStatus::EvidencePeriodExpired
        {
            panic!("Refund is not in a state that can be approved as voucher");
        }

        // #1284: Same multisig gate as `approve_refund`; admin is not gated.
        if !is_admin {
            if let Some(policy) =
                refund_multisig::policy_for_amount(&env, &refund.merchant, refund.amount)
            {
                if !refund_multisig::record_approval(&env, &policy, refund_id, &admin) {
                    return;
                }
            }
        }

        if credit_amount <= 0 {
            panic!("credit_amount must be positive");
        }

        // Validate bonus cap
        let max_bonus_bps: u32 = env
            .storage()
            .instance()
            .get(&DataKey2::MaxVoucherBonusBps)
            .unwrap_or(DEFAULT_MAX_VOUCHER_BONUS_BPS);

        let max_credit =
            refund.amount + (refund.amount as u128 * max_bonus_bps as u128 / 10_000) as i128;

        if credit_amount > max_credit {
            panic!("VoucherBonusExceedsCap");
        }

        if expiry_ledger <= env.ledger().sequence() as u64 {
            panic!("expiry_ledger must be in the future");
        }

        // Return the escrowed tokens to the contract (they stay locked — no transfer to customer).
        // The customer's escrowed funds remain in the contract; we simply change the refund status
        // and create the credit record. The escrowed amount is effectively retained by the merchant
        // (the contract holds it on their behalf). Return it to the merchant.
        let client = token::Client::new(&env, &refund.token);
        client.transfer(
            &env.current_contract_address(),
            &refund.merchant,
            &refund.amount,
        );

        // Mark refund as processed (voucher path)
        let now = env.ledger().timestamp();
        refund.status = RefundStatus::Processed;
        refund.approved_at = Some(now);
        refund.processed_at = Some(now);

        env.storage()
            .persistent()
            .set(&DataKey::Refund(refund_id), &refund);
        env.storage().persistent().extend_ttl(
            &DataKey::Refund(refund_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        // Remove from pending queue
        Self::remove_from_pending_queue(&env, refund_id);

        // Create or update the StoreCredit record
        // Store credit is held by the refund's destination (the payer by default).
        let credit_holder = Self::refund_recipient(&refund);
        let credit_key = DataKey::StoreCredit(refund.merchant.clone(), credit_holder.clone());
        let existing: Option<StoreCredit> = env.storage().persistent().get(&credit_key);

        let new_credit = if let Some(mut existing_credit) = existing {
            // Accumulate onto existing credit
            existing_credit.credit_amount += credit_amount;
            // Use the later expiry
            if expiry_ledger > existing_credit.expiry_ledger {
                existing_credit.expiry_ledger = expiry_ledger;
            }
            existing_credit
        } else {
            StoreCredit {
                refund_id,
                merchant: refund.merchant.clone(),
                customer: credit_holder.clone(),
                credit_amount,
                expiry_ledger,
                extension_used: false,
            }
        };

        env.storage().persistent().set(&credit_key, &new_credit);
        env.storage().persistent().extend_ttl(
            &credit_key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        Self::update_stats_on_approve(&env, &refund.merchant);
        Self::update_stats_on_process(&env, &refund.merchant, refund.amount);

        events::emit_store_credit_issued(
            &env,
            refund_id,
            credit_holder,
            refund.merchant.clone(),
            credit_amount,
            expiry_ledger,
        );

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Apply store credit against a payment at settlement time.
    /// Deducts `credit_amount` from the customer's store-credit balance for the given merchant.
    /// Partial redemption is supported; remaining credit is preserved.
    /// Returns the actual amount of credit applied.
    pub fn apply_store_credit(
        env: Env,
        customer: Address,
        merchant: Address,
        payment_id: u32,
        credit_amount: i128,
    ) -> i128 {
        Self::require_not_paused(&env);
        customer.require_auth();

        if credit_amount <= 0 {
            panic!("credit_amount must be positive");
        }

        let credit_key = DataKey::StoreCredit(merchant.clone(), customer.clone());
        let mut credit: StoreCredit = env
            .storage()
            .persistent()
            .get(&credit_key)
            .expect("StoreCreditNotFound");

        // Check expiry
        if env.ledger().sequence() as u64 > credit.expiry_ledger {
            panic!("StoreCreditExpired");
        }

        if credit.credit_amount <= 0 {
            panic!("StoreCreditExhausted");
        }

        // Clamp to available balance
        let applied = if credit_amount > credit.credit_amount {
            credit.credit_amount
        } else {
            credit_amount
        };

        let remaining = credit.credit_amount - applied;
        credit.credit_amount = remaining;

        env.storage().persistent().set(&credit_key, &credit);
        env.storage().persistent().extend_ttl(
            &credit_key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_store_credit_redeemed(
            &env, payment_id, customer, merchant, applied, remaining,
        );

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);

        applied
    }

    /// Merchant extends the expiry of a customer's store-credit record once.
    /// Only one extension is permitted per credit record.
    pub fn extend_store_credit_expiry(
        env: Env,
        merchant: Address,
        customer: Address,
        new_expiry_ledger: u64,
    ) {
        Self::require_not_paused(&env);
        merchant.require_auth();

        let credit_key = DataKey::StoreCredit(merchant.clone(), customer.clone());
        let mut credit: StoreCredit = env
            .storage()
            .persistent()
            .get(&credit_key)
            .expect("StoreCreditNotFound");

        if credit.merchant != merchant {
            panic!("Only the issuing merchant can extend store credit expiry");
        }

        if credit.extension_used {
            panic!("StoreCreditExtensionAlreadyUsed");
        }

        if new_expiry_ledger <= credit.expiry_ledger {
            panic!("new_expiry_ledger must be later than current expiry");
        }

        credit.expiry_ledger = new_expiry_ledger;
        credit.extension_used = true;

        env.storage().persistent().set(&credit_key, &credit);
        env.storage().persistent().extend_ttl(
            &credit_key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Get the store-credit record for a (merchant, customer) pair.
    pub fn get_store_credit(env: Env, merchant: Address, customer: Address) -> StoreCredit {
        env.storage()
            .persistent()
            .get(&DataKey::StoreCredit(merchant, customer))
            .expect("StoreCreditNotFound")
    }

    /// #1278: Merchant opts all of its store credit into expiry conversion (or out).
    pub fn set_credit_conversion_default(env: Env, merchant: Address, enabled: bool) {
        Self::require_not_paused(&env);
        merchant.require_auth();

        let key = DataKey3::StoreCreditConversionDefault(merchant);
        env.storage().persistent().set(&key, &enabled);
        env.storage()
            .persistent()
            .extend_ttl(&key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
    }

    /// #1278: Merchant opts a single store-credit voucher into expiry conversion (or out).
    /// The voucher must exist. A voucher is convertible if either this flag or the
    /// merchant-wide default is set.
    pub fn set_store_credit_conversion(
        env: Env,
        merchant: Address,
        customer: Address,
        enabled: bool,
    ) {
        Self::require_not_paused(&env);
        merchant.require_auth();

        if !env
            .storage()
            .persistent()
            .has(&DataKey::StoreCredit(merchant.clone(), customer.clone()))
        {
            panic!("StoreCreditNotFound");
        }

        let key = DataKey3::StoreCreditConversionOptIn(merchant, customer);
        env.storage().persistent().set(&key, &enabled);
        env.storage()
            .persistent()
            .extend_ttl(&key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
    }

    /// #1278: Whether a voucher is convertible to a token refund on expiry.
    pub fn get_store_credit_conversion(env: Env, merchant: Address, customer: Address) -> bool {
        Self::store_credit_conversion_enabled(&env, &merchant, &customer)
    }

    /// #1278: Converts the remaining balance of an expired, opted-in store credit into a
    /// token refund paid to the credit holder from the merchant's available canonical
    /// reserve. Callable by anyone once the credit has expired.
    ///
    /// The conversion is all-or-nothing. If the available reserve cannot cover the whole
    /// balance, a `StoreCreditConversionDeferred` event is emitted, nothing else changes,
    /// and 0 is returned so the conversion can be retried after the reserve is topped up.
    /// Returns the amount paid out.
    pub fn convert_expired_store_credit(env: Env, merchant: Address, customer: Address) -> i128 {
        Self::require_not_paused(&env);

        let credit_key = DataKey::StoreCredit(merchant.clone(), customer.clone());
        let mut credit: StoreCredit = env
            .storage()
            .persistent()
            .get(&credit_key)
            .expect("StoreCreditNotFound");

        if env.ledger().sequence() as u64 <= credit.expiry_ledger {
            panic!("StoreCreditNotExpired");
        }
        if !Self::store_credit_conversion_enabled(&env, &merchant, &customer) {
            panic!("StoreCreditConversionNotEnabled");
        }

        let amount = credit.credit_amount;
        if amount <= 0 {
            panic!("StoreCreditExhausted");
        }

        let balance_key = DataKey2::MerchantReserveBalance(merchant.clone());
        let balance: i128 = env.storage().persistent().get(&balance_key).unwrap_or(0);
        let available = (balance - Self::reserve_locked(&env, &merchant)).max(0);

        let reserve_token: Option<Address> = env.storage().instance().get(&DataKey2::ReserveToken);
        let token = match reserve_token {
            Some(t) if available >= amount => t,
            _ => {
                events::emit_store_credit_conversion_deferred(
                    &env,
                    credit.refund_id,
                    merchant,
                    customer,
                    amount,
                    available,
                );
                return 0;
            }
        };

        credit.credit_amount = 0;
        env.storage().persistent().set(&credit_key, &credit);
        env.storage().persistent().extend_ttl(
            &credit_key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        let remaining_reserve = balance - amount;
        env.storage()
            .persistent()
            .set(&balance_key, &remaining_reserve);
        env.storage().persistent().extend_ttl(
            &balance_key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        token::Client::new(&env, &token).transfer(
            &env.current_contract_address(),
            &customer,
            &amount,
        );

        events::emit_store_credit_converted(
            &env,
            credit.refund_id,
            merchant,
            customer,
            amount,
            remaining_reserve,
        );

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);

        amount
    }

    fn store_credit_conversion_enabled(env: &Env, merchant: &Address, customer: &Address) -> bool {
        let merchant_default: bool = env
            .storage()
            .persistent()
            .get(&DataKey3::StoreCreditConversionDefault(merchant.clone()))
            .unwrap_or(false);
        merchant_default
            || env
                .storage()
                .persistent()
                .get(&DataKey3::StoreCreditConversionOptIn(
                    merchant.clone(),
                    customer.clone(),
                ))
                .unwrap_or(false)
    }

    /// Admin sets the maximum voucher bonus in basis points (e.g. 500 = 5% above refund amount).
    pub fn set_max_voucher_bonus_bps(env: Env, admin: Address, max_bps: u32) {
        Self::require_admin(&env, &admin);
        if max_bps > 10_000 {
            panic!("max_bps cannot exceed 10000");
        }
        env.storage()
            .instance()
            .set(&DataKey2::MaxVoucherBonusBps, &max_bps);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Get the configured max voucher bonus BPS.
    pub fn get_max_voucher_bonus_bps(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey2::MaxVoucherBonusBps)
            .unwrap_or(DEFAULT_MAX_VOUCHER_BONUS_BPS)
    }

    pub fn set_refund_tiers(env: Env, admin: Address, tiers: Vec<(u64, u32)>) {
        Self::require_admin(&env, &admin);
        Self::validate_refund_tiers(&tiers);
        env.storage().instance().set(&DataKey::RefundTiers, &tiers);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    pub fn get_refund_tiers(env: Env) -> Vec<(u64, u32)> {
        env.storage()
            .instance()
            .get(&DataKey::RefundTiers)
            .unwrap_or(Vec::new(&env))
    }

    /// Auto-approve a refund once the dispute window has elapsed without merchant action.
    /// Callable by anyone. Panics if the merchant has already approved or rejected the refund,
    /// or if the dispute window has not yet elapsed.
    pub fn auto_approve_refund(env: Env, refund_id: u32) {
        Self::require_not_paused(&env);

        let mut refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");

        if refund.status != RefundStatus::Requested {
            panic!("Refund has already been acted on");
        }
        // #1284: Auto-approval is not a multisig approval; large refunds stay pending.
        refund_multisig::require_below_threshold(&env, &refund.merchant, refund.amount);

        Self::ensure_required_evidence(&env, &refund);

        let dispute_window: u64 = env
            .storage()
            .instance()
            .get(&DataKey::DisputeWindow)
            .expect("Dispute window not configured");

        let now = env.ledger().timestamp();
        if now <= refund.requested_at + dispute_window {
            panic!("Dispute window has not elapsed");
        }

        let fee_bps: u32 = env
            .storage()
            .instance()
            .get(&DataKey::RefundFeeBps)
            .unwrap_or(0);

        let fee_amount = if fee_bps > 0 {
            (refund.amount as u128 * fee_bps as u128 / 10_000) as i128
        } else {
            0
        };

        let customer_amount = refund.amount - fee_amount;

        let client = token::Client::new(&env, &refund.token);
        if customer_amount > 0 {
            client.transfer(
                &env.current_contract_address(),
                &Self::refund_recipient(&refund),
                &customer_amount,
            );
        }

        // Transfer fee to fee recipient if configured
        if fee_amount > 0 {
            if let Some(fee_recipient) = Self::processing_fee_destination(&env) {
                client.transfer(&env.current_contract_address(), &fee_recipient, &fee_amount);
                events::emit_refund_fee_collected(&env, refund_id, fee_amount);
            }
        }

        refund.status = RefundStatus::Processed;
        refund.processed_at = Some(now);
        refund.auto_approved_source = Some(String::from_str(&env, "dispute_window"));
        refund.fee_amount = if fee_amount > 0 {
            Some(fee_amount)
        } else {
            None
        };

        env.storage()
            .persistent()
            .set(&DataKey::Refund(refund_id), &refund);
        env.storage().persistent().extend_ttl(
            &DataKey::Refund(refund_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        Self::update_stats_on_process(&env, &refund.merchant, refund.amount);

        // #583: Auto-approval after dispute window = merchant missed the deadline.
        Self::record_sla_auto_approved(&env, &refund.merchant, true);
        // #1171: Compensate the customer from the merchant reserve.
        Self::apply_sla_penalty(&env, &refund);

        events::emit_refund_auto_approved(&env, refund_id, refund.customer, refund.amount);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Add a merchant to the auto-approval whitelist. Admin only.
    pub fn add_to_auto_approve(env: Env, admin: Address, merchant: Address) {
        Self::require_admin(&env, &admin);

        let mut whitelist: Vec<Address> = env
            .storage()
            .persistent()
            .get(&DataKey::AutoApprovedMerchants)
            .unwrap_or(Vec::new(&env));

        // Check if already whitelisted
        for addr in whitelist.iter() {
            if addr == merchant {
                panic!("Merchant already whitelisted");
            }
        }

        whitelist.push_back(merchant);
        env.storage()
            .persistent()
            .set(&DataKey::AutoApprovedMerchants, &whitelist);
        env.storage().persistent().extend_ttl(
            &DataKey::AutoApprovedMerchants,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Remove a merchant from the auto-approval whitelist. Admin only.
    pub fn remove_from_auto_approve(env: Env, admin: Address, merchant: Address) {
        Self::require_admin(&env, &admin);

        let whitelist: Vec<Address> = env
            .storage()
            .persistent()
            .get(&DataKey::AutoApprovedMerchants)
            .unwrap_or(Vec::new(&env));

        let mut found = false;
        let mut new_whitelist = Vec::new(&env);
        for addr in whitelist.iter() {
            if addr != merchant {
                new_whitelist.push_back(addr);
            } else {
                found = true;
            }
        }

        if !found {
            panic!("Merchant not in whitelist");
        }

        env.storage()
            .persistent()
            .set(&DataKey::AutoApprovedMerchants, &new_whitelist);
        env.storage().persistent().extend_ttl(
            &DataKey::AutoApprovedMerchants,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Get a page of the auto-approval whitelist.
    ///
    /// Returns at most `limit` merchants starting at `offset`. An `offset` at
    /// or past the end of the list (or a `limit` of `0`) yields an empty
    /// vector, while a page that straddles the end returns only the remaining
    /// entries.
    pub fn get_auto_approved_merchants(env: Env, offset: u32, limit: u32) -> Vec<Address> {
        let whitelist: Vec<Address> = env
            .storage()
            .persistent()
            .get(&DataKey::AutoApprovedMerchants)
            .unwrap_or(Vec::new(&env));

        let total = whitelist.len();
        if limit == 0 || offset >= total {
            return Vec::new(&env);
        }

        let end = offset.saturating_add(limit).min(total);
        let mut page: Vec<Address> = Vec::new(&env);
        for i in offset..end {
            if let Some(addr) = whitelist.get(i) {
                page.push_back(addr);
            }
        }
        page
    }

    // -------------------------------------------------------------------------
    // #166: Per-Customer Refund Request Cooldown Period
    // -------------------------------------------------------------------------

    /// Admin waives the cooldown for a specific customer for their next request only.
    /// Removes the LastRefundRequest entry from temporary storage.
    pub fn waive_cooldown(env: Env, admin: Address, customer: Address) {
        Self::require_admin(&env, &admin);
        env.storage()
            .temporary()
            .remove(&DataKey::LastRefundRequest(customer));
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Get the configured refund cooldown in seconds.
    pub fn get_refund_cooldown(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&DataKey::RefundCooldown)
            .unwrap_or(0)
    }

    // -------------------------------------------------------------------------
    // #167: Delegated Refund Approval for Merchant Sub-Admins
    // -------------------------------------------------------------------------

    /// Add a delegate that can approve/reject refunds for a specific merchant.
    /// Maximum 5 delegates per merchant. Only the merchant can call this.
    /// #1174: `max_approve_amount` optionally caps the refund amount this delegate
    /// may approve; larger refunds need the merchant, admin, or a higher-capped delegate.
    pub fn add_delegate(
        env: Env,
        merchant: Address,
        delegate: Address,
        max_approve_amount: Option<i128>,
    ) {
        Self::require_not_paused(&env);
        merchant.require_auth();

        if let Some(cap) = max_approve_amount {
            if cap <= 0 {
                panic!("Delegate approval cap must be positive");
            }
        }

        let key = DataKey::MerchantDelegates(merchant.clone());
        let mut delegates: Vec<Address> = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or(Vec::new(&env));

        if delegates.len() >= 5 {
            panic!("Maximum 5 delegates per merchant");
        }

        for addr in delegates.iter() {
            if addr == delegate {
                panic!("Address is already a delegate");
            }
        }

        delegates.push_back(delegate.clone());
        env.storage().persistent().set(&key, &delegates);
        env.storage().persistent().extend_ttl(
            &key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        let cap_key = DataKey3::DelegateApproveCap(merchant.clone(), delegate.clone());
        if let Some(cap) = max_approve_amount {
            env.storage().persistent().set(&cap_key, &cap);
            env.storage().persistent().extend_ttl(
                &cap_key,
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );
        } else {
            env.storage().persistent().remove(&cap_key);
        }

        events::emit_delegate_added(&env, merchant.clone(), delegate.clone());
        events::emit_delegate_limit_set(&env, merchant, delegate, max_approve_amount);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Remove a delegate from a merchant's delegate list. Only the merchant can call this.
    pub fn remove_delegate(env: Env, merchant: Address, delegate: Address) {
        Self::require_not_paused(&env);
        merchant.require_auth();

        let key = DataKey::MerchantDelegates(merchant.clone());
        let delegates: Vec<Address> = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or(Vec::new(&env));

        let mut new_delegates = Vec::new(&env);
        let mut found = false;
        for addr in delegates.iter() {
            if addr == delegate {
                found = true;
            } else {
                new_delegates.push_back(addr);
            }
        }

        if !found {
            panic!("Address is not a delegate");
        }

        env.storage()
            .persistent()
            .remove(&DataKey3::DelegateApproveCap(merchant.clone(), delegate.clone()));
        env.storage()
            .persistent()
            .remove(&DataKey3::DelegateDailyCap(merchant.clone(), delegate.clone()));
        env.storage()
            .persistent()
            .remove(&DataKey3::DelegateDailyApprovals(merchant.clone(), delegate.clone()));

        env.storage().persistent().set(&key, &new_delegates);
        env.storage().persistent().extend_ttl(
            &key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Get the list of delegates for a merchant.
    pub fn get_delegates(env: Env, merchant: Address) -> Vec<Address> {
        env.storage()
            .persistent()
            .get(&DataKey::MerchantDelegates(merchant))
            .unwrap_or(Vec::new(&env))
    }

    /// #1174: Each delegate of `merchant` with its approval cap (None = uncapped).
    pub fn get_delegate_limits(env: Env, merchant: Address) -> Vec<DelegateLimit> {
        let delegates: Vec<Address> = env
            .storage()
            .persistent()
            .get(&DataKey::MerchantDelegates(merchant.clone()))
            .unwrap_or(Vec::new(&env));
        let mut out = Vec::new(&env);
        for delegate in delegates.iter() {
            let max_approve_amount: Option<i128> = env
                .storage()
                .persistent()
                .get(&DataKey3::DelegateApproveCap(merchant.clone(), delegate.clone()));
            out.push_back(DelegateLimit {
                delegate,
                max_approve_amount,
            });
        }
        out
    }

    /// #1283: Set or clear (`None`) a delegate's rolling 24-hour approval cap.
    /// The cap bounds the total amount the delegate may approve in any 24h window,
    /// on top of the per-approval cap from #1174. Only the merchant can call this.
    pub fn set_delegate_daily_cap(
        env: Env,
        merchant: Address,
        delegate: Address,
        daily_cap: Option<i128>,
    ) {
        Self::require_not_paused(&env);
        merchant.require_auth();

        if let Some(cap) = daily_cap {
            if cap <= 0 {
                panic!("Delegate daily cap must be positive");
            }
        }
        if !Self::is_merchant_delegate(&env, &merchant, &delegate) {
            panic!("Address is not a delegate");
        }

        let key = DataKey3::DelegateDailyCap(merchant.clone(), delegate.clone());
        if let Some(cap) = daily_cap {
            env.storage().persistent().set(&key, &cap);
            env.storage().persistent().extend_ttl(
                &key,
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );
        } else {
            env.storage().persistent().remove(&key);
        }

        events::emit_delegate_daily_cap_set(&env, merchant, delegate, daily_cap);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// #1283: Remaining amount `delegate` may still approve for `merchant` in the
    /// rolling 24-hour window. `None` means the delegate has no daily cap.
    pub fn get_delegate_daily_allowance(
        env: Env,
        merchant: Address,
        delegate: Address,
    ) -> Option<i128> {
        let cap: i128 = env
            .storage()
            .persistent()
            .get(&DataKey3::DelegateDailyCap(merchant.clone(), delegate.clone()))?;
        let spent = Self::delegate_daily_spent(&env, &merchant, &delegate);
        Some(cap.saturating_sub(spent).max(0))
    }

    // -------------------------------------------------------------------------
    // #1176: Revoke a mistaken approval before it is processed
    // -------------------------------------------------------------------------

    /// Admin sets the window (seconds after approval) during which a merchant may revoke it.
    pub fn set_revoke_approval_window(env: Env, admin: Address, seconds: u64) {
        Self::require_admin(&env, &admin);
        if seconds == 0 {
            panic!("Revoke window must be positive");
        }
        env.storage()
            .instance()
            .set(&DataKey3::RevokeApprovalWindow, &seconds);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    pub fn get_revoke_approval_window(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&DataKey3::RevokeApprovalWindow)
            .unwrap_or(DEFAULT_REVOKE_APPROVAL_WINDOW_SECONDS)
    }

    /// Merchant revokes an approval made by mistake, before `process_refund`.
    /// Any restocking fee released on approval is returned to escrow. The
    /// customer is notified by event and may `appeal_refund` within the appeal window.
    pub fn revoke_refund_approval(
        env: Env,
        merchant: Address,
        refund_id: u32,
        reason_hash: BytesN<32>,
    ) {
        Self::require_not_paused(&env);
        merchant.require_auth();

        let mut refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");

        if refund.merchant != merchant {
            panic!("Only the refund's merchant can revoke an approval");
        }
        if refund.status != RefundStatus::Approved {
            panic!("Refund is not in approved status");
        }
        if env
            .storage()
            .persistent()
            .has(&DataKey3::ApprovalReserveDraw(refund_id))
        {
            panic!("Approval already disbursed from reserve");
        }

        let now = env.ledger().timestamp();
        let approved_at = refund.approved_at.expect("Approval timestamp missing");
        let window = Self::get_revoke_approval_window(env.clone());
        if now > approved_at + window {
            panic!("Revoke window has expired");
        }

        // Return any restocking fee the merchant received on approval.
        if refund.restocking_fee > 0 {
            let client = token::Client::new(&env, &refund.token);
            client.transfer(&merchant, &env.current_contract_address(), &refund.restocking_fee);
            refund.restocking_fee = 0;
        }

        refund.status = RefundStatus::ApprovalRevoked;
        refund.approved_at = None;
        // Appeal window is measured from the revocation.
        refund.rejected_at = Some(now);

        env.storage()
            .persistent()
            .set(&DataKey::Refund(refund_id), &refund);
        env.storage().persistent().extend_ttl(
            &DataKey::Refund(refund_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        let rk = DataKey3::ApprovalRevocation(refund_id);
        env.storage().persistent().set(&rk, &reason_hash);
        env.storage()
            .persistent()
            .extend_ttl(&rk, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);

        let appeal_window: u64 = env
            .storage()
            .instance()
            .get(&DataKey::AppealWindow)
            .unwrap_or(0);

        events::emit_refund_approval_revoked(
            &env,
            refund_id,
            merchant,
            refund.customer.clone(),
            reason_hash,
            now + appeal_window,
        );

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// #1176: Reason hash recorded when the refund's approval was revoked.
    pub fn get_approval_revocation(env: Env, refund_id: u32) -> Option<BytesN<32>> {
        env.storage()
            .persistent()
            .get(&DataKey3::ApprovalRevocation(refund_id))
    }

    // -------------------------------------------------------------------------
    // #1177: Installment plans for large refunds
    // -------------------------------------------------------------------------

    /// Merchant proposes paying a requested refund in `installment_count`
    /// equal installments, one every `interval_seconds`. Replaces any
    /// not-yet-accepted proposal.
    pub fn propose_installment_plan(
        env: Env,
        merchant: Address,
        refund_id: u32,
        installment_count: u32,
        interval_seconds: u64,
    ) {
        Self::require_not_paused(&env);
        merchant.require_auth();

        let refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");

        if refund.merchant != merchant {
            panic!("Only the refund's merchant can propose an installment plan");
        }
        let key = DataKey3::InstallmentPlan(refund_id);
        if let Some(existing) = env.storage().persistent().get::<_, InstallmentPlan>(&key) {
            if existing.accepted {
                panic!("Installment plan already active");
            }
        }
        if refund.status != RefundStatus::Requested {
            panic!("Refund is not in requested status");
        }
        if installment_count < MIN_INSTALLMENTS || installment_count > MAX_INSTALLMENTS {
            panic!("Invalid installment count");
        }
        if interval_seconds == 0 {
            panic!("Installment interval must be positive");
        }


        let installment_amount = refund.amount / installment_count as i128;
        if installment_amount <= 0 {
            panic!("Refund too small for installments");
        }

        let plan = InstallmentPlan {
            refund_id,
            total_amount: refund.amount,
            installment_amount,
            installment_count,
            interval_seconds,
            paid_count: 0,
            paid_amount: 0,
            remaining_amount: refund.amount,
            next_due_at: 0,
            accepted: false,
            escalated: false,
        };
        Self::save_installment_plan(&env, &plan);

        events::emit_installment_plan_proposed(
            &env,
            refund_id,
            merchant,
            installment_count,
            installment_amount,
            interval_seconds,
        );
    }

    /// Customer accepts the merchant's proposed installment plan.
    pub fn accept_installment_plan(env: Env, customer: Address, refund_id: u32) {
        Self::require_not_paused(&env);
        customer.require_auth();

        let mut refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");

        if refund.customer != customer {
            panic!("Only the refund's customer can accept the plan");
        }
        let mut plan: InstallmentPlan = env
            .storage()
            .persistent()
            .get(&DataKey3::InstallmentPlan(refund_id))
            .expect("No installment plan proposed");
        if plan.accepted {
            panic!("Installment plan already active");
        }
        if refund.status != RefundStatus::Requested {
            panic!("Refund is not in requested status");
        }

        let now = env.ledger().timestamp();
        plan.accepted = true;
        plan.next_due_at = now + plan.interval_seconds;
        Self::save_installment_plan(&env, &plan);

        refund.status = RefundStatus::InInstallments;
        refund.approved_at = Some(now);
        Self::save_refund(&env, &refund);
        Self::remove_from_pending_queue(&env, refund_id);

        events::emit_installment_plan_accepted(&env, refund_id, customer, plan.next_due_at);
    }

    /// Merchant pays the next installment directly to the refund recipient.
    /// The final installment covers any rounding remainder and completes the refund.
    pub fn pay_installment(env: Env, merchant: Address, refund_id: u32) {
        Self::require_not_paused(&env);
        merchant.require_auth();

        let mut refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");

        if refund.merchant != merchant {
            panic!("Only the refund's merchant can pay installments");
        }
        if refund.status != RefundStatus::InInstallments {
            panic!("Refund is not being paid in installments");
        }
        let mut plan: InstallmentPlan = env
            .storage()
            .persistent()
            .get(&DataKey3::InstallmentPlan(refund_id))
            .expect("No installment plan proposed");

        let now = env.ledger().timestamp();
        if now > plan.next_due_at {
            panic!("Installment overdue");
        }

        let amount = if plan.paid_count + 1 >= plan.installment_count {
            plan.remaining_amount
        } else {
            plan.installment_amount
        };

        let client = token::Client::new(&env, &refund.token);
        client.transfer(&merchant, &Self::refund_recipient(&refund), &amount);

        plan.paid_count += 1;
        plan.paid_amount += amount;
        plan.remaining_amount -= amount;

        if plan.remaining_amount == 0 {
            refund.status = RefundStatus::Processed;
            refund.processed_at = Some(now);
            Self::save_refund(&env, &refund);
            Self::update_stats_on_process(&env, &refund.merchant, refund.amount);
        } else {
            plan.next_due_at += plan.interval_seconds;
        }
        Self::save_installment_plan(&env, &plan);

        events::emit_installment_paid(
            &env,
            refund_id,
            plan.paid_count,
            amount,
            plan.paid_amount,
            plan.remaining_amount,
        );
    }

    /// Permissionless: once an installment is overdue, escalate the refund to
    /// senior review. The refund amount is reduced to what remains unpaid, so
    /// senior resolution only covers the outstanding balance.
    pub fn report_missed_installment(env: Env, refund_id: u32) {
        Self::require_not_paused(&env);

        let mut refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");
        if refund.status != RefundStatus::InInstallments {
            panic!("Refund is not being paid in installments");
        }
        let mut plan: InstallmentPlan = env
            .storage()
            .persistent()
            .get(&DataKey3::InstallmentPlan(refund_id))
            .expect("No installment plan proposed");

        if env.ledger().timestamp() <= plan.next_due_at {
            panic!("Installment not yet overdue");
        }

        let senior_arbiter: Address = env
            .storage()
            .instance()
            .get(&DataKey2::SeniorArbiter)
            .expect("SeniorArbiterNotConfigured");
        let senior_window: u32 = env
            .storage()
            .instance()
            .get(&DataKey2::SeniorReviewDeadlineLedgers)
            .unwrap_or(DEFAULT_SENIOR_REVIEW_DEADLINE_LEDGERS);

        plan.escalated = true;
        Self::save_installment_plan(&env, &plan);

        refund.status = RefundStatus::EscalatedToSenior;
        refund.amount = plan.remaining_amount;
        refund.senior_review_deadline_ledger = env.ledger().sequence() + senior_window;
        Self::save_refund(&env, &refund);

        events::emit_installment_missed(
            &env,
            refund_id,
            plan.paid_count,
            plan.remaining_amount,
            plan.next_due_at,
        );
        events::emit_refund_escalated(
            &env,
            refund_id,
            env.current_contract_address(),
            senior_arbiter,
        );
    }

    pub fn get_installment_plan(env: Env, refund_id: u32) -> Option<InstallmentPlan> {
        env.storage()
            .persistent()
            .get(&DataKey3::InstallmentPlan(refund_id))
    }

    // -------------------------------------------------------------------------
    // #168: Refund Request Expiry with Auto-Cancellation
    // -------------------------------------------------------------------------

    /// Cancel a refund request. Only callable by the requesting customer while status is Requested.
    /// Returns escrowed funds to the customer.
    pub fn cancel_refund_request(env: Env, customer: Address, refund_id: u32) {
        Self::require_not_paused(&env);
        customer.require_auth();

        let mut refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");

        if refund.customer != customer {
            panic!("Only the requesting customer can cancel this refund");
        }

        if refund.status != RefundStatus::Requested {
            panic!("Only Requested refunds can be cancelled");
        }

        // Return escrowed funds to customer
        let client = token::Client::new(&env, &refund.token);
        client.transfer(
            &env.current_contract_address(),
            &Self::refund_recipient(&refund),
            &refund.amount,
        );

        refund.status = RefundStatus::Cancelled;

        env.storage()
            .persistent()
            .set(&DataKey::Refund(refund_id), &refund);
        env.storage().persistent().extend_ttl(
            &DataKey::Refund(refund_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        // Remove from pending queue
        Self::remove_from_pending_queue(&env, refund_id);

        // Update fraud score: increment if cancelled after dispute window (+1)
        // This penalizes buyers who cancel after the merchant has had time to review
        let dispute_window: u64 = env
            .storage()
            .instance()
            .get(&DataKey::DisputeWindow)
            .unwrap_or(0);
        let now = env.ledger().timestamp();
        if now > refund.requested_at + dispute_window {
            Self::increment_fraud_score(
                &env,
                &refund.customer,
                Symbol::new(&env, "cancelled_late"),
            );
        }

        events::emit_refund_request_cancelled(&env, refund_id, customer);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Auto-cancel a refund request that has been in Requested status beyond
    /// `customer_cancel_window_seconds`. Callable by anyone after the window expires.
    /// Returns escrowed funds to the customer.
    pub fn auto_cancel_expired_request(env: Env, refund_id: u32) {
        Self::require_not_paused(&env);

        let mut refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");

        if refund.status != RefundStatus::Requested {
            panic!("Only Requested refunds can be auto-cancelled");
        }

        let cancel_window: u64 = env
            .storage()
            .instance()
            .get(&DataKey::CustomerCancelWindow)
            .expect("Customer cancel window not configured");

        let now = env.ledger().timestamp();
        if now <= refund.requested_at + cancel_window {
            panic!("Customer cancel window has not elapsed");
        }

        // Return escrowed funds to customer
        let client = token::Client::new(&env, &refund.token);
        client.transfer(
            &env.current_contract_address(),
            &Self::refund_recipient(&refund),
            &refund.amount,
        );

        let cancelled_by = refund.customer.clone();
        refund.status = RefundStatus::Cancelled;

        env.storage()
            .persistent()
            .set(&DataKey::Refund(refund_id), &refund);
        env.storage().persistent().extend_ttl(
            &DataKey::Refund(refund_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        // Remove from pending queue
        Self::remove_from_pending_queue(&env, refund_id);

        events::emit_refund_request_cancelled(&env, refund_id, cancelled_by);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Get the configured customer cancel window in seconds.
    pub fn get_customer_cancel_window(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&DataKey::CustomerCancelWindow)
            .expect("Customer cancel window not configured")
    }

    // -------------------------------------------------------------------------
    // Fraud Score Tracking Functions
    // -------------------------------------------------------------------------

    /// Set the fraud score block threshold. Admin only.
    /// Buyers at or above this threshold cannot submit new refund requests.
    pub fn set_fraud_score_block_threshold(env: Env, admin: Address, threshold: u32) {
        Self::require_admin(&env, &admin);

        if threshold == 0 {
            panic!("Threshold must be positive");
        }

        let old_threshold: u32 = env
            .storage()
            .instance()
            .get(&DataKey::FraudScoreBlockThreshold)
            .unwrap_or(10);

        env.storage()
            .instance()
            .set(&DataKey::FraudScoreBlockThreshold, &threshold);

        events::emit_fraud_score_block_threshold_updated(&env, old_threshold, threshold);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Get the current fraud score block threshold.
    pub fn get_fraud_score_block_threshold(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::FraudScoreBlockThreshold)
            .unwrap_or(10)
    }

    // -------------------------------------------------------------------------
    // #228: Refund Merchant Auto-Approval Threshold
    // -------------------------------------------------------------------------

    /// Merchant sets their auto-approval threshold.
    /// Refund requests with amount <= threshold are auto-approved (unless fraud score cap blocks).
    /// Set to 0 to disable auto-approval by threshold.
    pub fn set_auto_approve_threshold(env: Env, merchant: Address, amount: i128) {
        Self::require_not_paused(&env);
        merchant.require_auth();

        if amount < 0 {
            panic!("Threshold amount cannot be negative");
        }

        env.storage()
            .instance()
            .set(&DataKey::AutoApproveThreshold(merchant.clone()), &amount);

        events::emit_auto_approve_threshold_set(&env, merchant, amount);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Get the auto-approval threshold for a merchant. Returns 0 if not set (disabled).
    pub fn get_auto_approve_threshold(env: Env, merchant: Address) -> i128 {
        env.storage()
            .instance()
            .get(&DataKey::AutoApproveThreshold(merchant))
            .unwrap_or(0)
    }

    // -------------------------------------------------------------------------
    // Trusted-customer fast lane
    // -------------------------------------------------------------------------

    /// Admin sets who qualifies as a trusted customer: at least
    /// `min_completed_payments` completed payments, a clean abuse record and a
    /// fraud score of at most `max_fraud_score`.
    pub fn set_fast_lane_criteria(
        env: Env,
        admin: Address,
        min_completed_payments: u32,
        max_fraud_score: u32,
    ) {
        Self::require_admin(&env, &admin);

        if min_completed_payments == 0 {
            panic!("min_completed_payments must be positive");
        }
        if min_completed_payments > MAX_FAST_LANE_MIN_PAYMENTS {
            panic!("min_completed_payments exceeds maximum");
        }

        env.storage().instance().set(
            &DataKey2::FastLaneCriteria,
            &FastLaneCriteria {
                min_completed_payments,
                max_fraud_score,
            },
        );
        events::emit_fast_lane_criteria_set(&env, min_completed_payments, max_fraud_score);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Returns the fast-lane criteria, or `None` when the fast lane is disabled.
    pub fn get_fast_lane_criteria(env: Env) -> Option<FastLaneCriteria> {
        env.storage().instance().get(&DataKey2::FastLaneCriteria)
    }

    /// Merchant opts in to the fast lane. Refund requests from fast-lane
    /// customers for at most `max_amount` are approved automatically.
    pub fn opt_in_fast_lane(env: Env, merchant: Address, max_amount: i128) {
        Self::require_not_paused(&env);
        merchant.require_auth();

        if max_amount <= 0 {
            panic!("Fast-lane max amount must be positive");
        }

        let key = DataKey2::FastLaneMaxAmount(merchant.clone());
        env.storage().persistent().set(&key, &max_amount);
        env.storage().persistent().extend_ttl(
            &key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        events::emit_fast_lane_opt_in(&env, merchant, max_amount);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Merchant leaves the fast lane; their refunds go back to the normal queue.
    pub fn opt_out_fast_lane(env: Env, merchant: Address) {
        Self::require_not_paused(&env);
        merchant.require_auth();

        let key = DataKey2::FastLaneMaxAmount(merchant.clone());
        if !env.storage().persistent().has(&key) {
            panic!("Merchant not opted in to fast lane");
        }
        env.storage().persistent().remove(&key);
        events::emit_fast_lane_opt_out(&env, merchant);
    }

    /// Returns the merchant's fast-lane max amount, or `None` if not opted in.
    pub fn get_fast_lane_max_amount(env: Env, merchant: Address) -> Option<i128> {
        Self::fast_lane_max_amount(&env, &merchant)
    }

    /// True when the customer qualifies for the fast lane: enough completed
    /// payments, no abuse score or active block, and a fraud score within the
    /// configured limit. Always false while no criteria are configured.
    pub fn is_fast_lane_customer(env: Env, customer: Address) -> bool {
        let criteria: FastLaneCriteria =
            match env.storage().instance().get(&DataKey2::FastLaneCriteria) {
                Some(c) => c,
                None => return false,
            };

        if Self::get_fraud_score(env.clone(), customer.clone()) > criteria.max_fraud_score {
            return false;
        }

        let abuse = Self::load_abuse_record_with_decay(&env, &customer);
        let current_ledger = env.ledger().sequence() as u64;
        if abuse.abuse_score > 0
            || (abuse.blocked_until_ledger > 0 && current_ledger <= abuse.blocked_until_ledger)
        {
            return false;
        }

        Self::completed_payments_at_least(&env, &customer, criteria.min_completed_payments)
    }

    fn fast_lane_max_amount(env: &Env, merchant: &Address) -> Option<i128> {
        env.storage()
            .persistent()
            .get(&DataKey2::FastLaneMaxAmount(merchant.clone()))
    }

    /// Counts the customer's own completed payments on the payment contract,
    /// stopping as soon as `needed` is reached.
    fn completed_payments_at_least(env: &Env, customer: &Address, needed: u32) -> bool {
        let payment_contract_addr: Address = match env
            .storage()
            .instance()
            .get(&DataKey::PaymentContractAddress)
        {
            Some(a) => a,
            None => return false,
        };
        let payment_client = payment_contract::PaymentContractClient::new(env, &payment_contract_addr);
        let ids = match payment_client.try_get_customer_payments(customer) {
            Ok(Ok(ids)) => ids,
            _ => return false,
        };

        let scan = ids.len().min(MAX_FAST_LANE_PAYMENT_SCAN);
        let mut completed: u32 = 0;
        for i in 0..scan {
            let payment_id = ids.get(i).unwrap();
            if let Ok(Ok(payment)) = payment_client.try_get_payment(&payment_id) {
                if payment.status == payment_contract::PaymentStatus::Completed
                    && payment.customer == *customer
                {
                    completed += 1;
                    if completed >= needed {
                        return true;
                    }
                }
            }
        }
        false
    }

    // -------------------------------------------------------------------------
    // #1172: Per-Reason-Code Auto-Approve Rules
    // -------------------------------------------------------------------------

    /// Merchant sets an auto-approve ceiling for one refund reason code.
    ///
    /// When a rule exists for a request's reason code it is evaluated *instead
    /// of* the merchant's global `AutoApproveThreshold`: the request is
    /// auto-approved only if `amount <= max_amount` and the buyer is below the
    /// global fraud score cap. A `max_amount` of 0 means requests with this
    /// reason are always sent for review, even if the global threshold would
    /// have approved them.
    pub fn set_reason_auto_approve(env: Env, merchant: Address, reason_code: u32, max_amount: i128) {
        Self::require_not_paused(&env);
        merchant.require_auth();

        if reason_code > MAX_REASON_CODE {
            panic!("Invalid reason code: must be 0-4");
        }
        if max_amount < 0 {
            panic!("Reason auto-approve amount cannot be negative");
        }

        let key = DataKey2::ReasonAutoApprove(merchant.clone(), reason_code);
        env.storage().persistent().set(&key, &max_amount);
        env.storage().persistent().extend_ttl(
            &key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_reason_auto_approve_set(&env, merchant, reason_code, max_amount);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Merchant removes the rule for a reason code, falling back to the
    /// global threshold for that reason.
    pub fn remove_reason_auto_approve(env: Env, merchant: Address, reason_code: u32) {
        Self::require_not_paused(&env);
        merchant.require_auth();

        let key = DataKey2::ReasonAutoApprove(merchant.clone(), reason_code);
        if !env.storage().persistent().has(&key) {
            panic!("Reason auto-approve rule not found");
        }
        env.storage().persistent().remove(&key);

        events::emit_reason_auto_approve_removed(&env, merchant, reason_code);
    }

    /// Returns the merchant's auto-approve ceiling for `reason_code`, if a
    /// rule has been configured.
    pub fn get_reason_auto_approve(env: Env, merchant: Address, reason_code: u32) -> Option<i128> {
        Self::reason_auto_approve_rule(&env, &merchant, reason_code)
    }

    fn reason_auto_approve_rule(env: &Env, merchant: &Address, reason_code: u32) -> Option<i128> {
        env.storage()
            .persistent()
            .get(&DataKey2::ReasonAutoApprove(merchant.clone(), reason_code))
    }

    /// #1277: Merchant sets how many customer evidence items must be submitted
    /// before a refund with `reason_code` can be approved. `count = 0` removes
    /// the requirement.
    pub fn set_required_evidence(env: Env, merchant: Address, reason_code: u32, count: u32) {
        Self::require_not_paused(&env);
        merchant.require_auth();

        if reason_code > MAX_REASON_CODE {
            panic!("Invalid reason code: must be 0-4");
        }
        if count > MAX_EVIDENCE_ITEMS {
            panic!("Required evidence count exceeds maximum");
        }

        let key = DataKey3::EvidenceRequirement(merchant.clone(), reason_code);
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

        events::emit_required_evidence_set(&env, merchant, reason_code, count);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// #1277: Returns the merchant's evidence requirements as reason code → count.
    /// Reason codes with no requirement are omitted.
    pub fn get_required_evidence(env: Env, merchant: Address) -> Map<u32, u32> {
        let mut requirements = Map::new(&env);
        for reason_code in 0..=MAX_REASON_CODE {
            let count = Self::required_evidence_count(&env, &merchant, reason_code);
            if count > 0 {
                requirements.set(reason_code, count);
            }
        }
        requirements
    }

    /// #1277: Customer submits evidence hashes for their own pending refund.
    /// Replaces any earlier submission. Required evidence must be present
    /// before the refund can be approved.
    pub fn submit_customer_evidence(
        env: Env,
        customer: Address,
        refund_id: u32,
        evidence_hashes: Vec<BytesN<32>>,
    ) {
        Self::require_not_paused(&env);
        customer.require_auth();

        let refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");
        if refund.customer != customer {
            panic!("Only the refund customer can submit evidence");
        }
        if refund.status != RefundStatus::Requested
            && refund.status != RefundStatus::EvidenceSubmitted
        {
            panic!("Customer evidence can only be submitted for pending refunds");
        }
        if evidence_hashes.len() > MAX_EVIDENCE_ITEMS {
            panic!("Too many evidence items");
        }

        let count = evidence_hashes.len();
        let key = DataKey3::CustomerEvidence(refund_id);
        env.storage().persistent().set(&key, &evidence_hashes);
        env.storage().persistent().extend_ttl(
            &key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_customer_evidence_submitted(&env, refund_id, customer, count);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// #1277: Returns the evidence hashes the customer submitted for a refund.
    pub fn get_customer_evidence(env: Env, refund_id: u32) -> Vec<BytesN<32>> {
        env.storage()
            .persistent()
            .get(&DataKey3::CustomerEvidence(refund_id))
            .unwrap_or(Vec::new(&env))
    }

    fn required_evidence_count(env: &Env, merchant: &Address, reason_code: u32) -> u32 {
        env.storage()
            .persistent()
            .get(&DataKey3::EvidenceRequirement(merchant.clone(), reason_code))
            .unwrap_or(0)
    }

    /// #1277: True when the customer has submitted at least as many evidence
    /// items as the merchant requires for the refund's reason code.
    fn required_evidence_met(env: &Env, refund: &Refund) -> bool {
        let required = Self::required_evidence_count(env, &refund.merchant, refund.reason_code);
        let provided: Vec<BytesN<32>> = env
            .storage()
            .persistent()
            .get(&DataKey3::CustomerEvidence(refund.id))
            .unwrap_or(Vec::new(env));
        provided.len() >= required
    }

    /// #1277: Panics until the customer has submitted the evidence the merchant requires.
    fn ensure_required_evidence(env: &Env, refund: &Refund) {
        if !Self::required_evidence_met(env, refund) {
            panic!("InsufficientEvidence: customer has not submitted the required evidence");
        }
    }

    /// True when the buyer's fraud score is below the global auto-approve cap.
    fn is_below_auto_approve_fraud_cap(env: &Env, buyer: &Address) -> bool {
        let fraud_cap: u32 = env
            .storage()
            .instance()
            .get(&DataKey::AutoApproveFraudScoreCap)
            .unwrap_or(u32::MAX);
        Self::get_fraud_score(env.clone(), buyer.clone()) < fraud_cap
    }

    /// Admin sets the global fraud score cap for auto-approval.
    /// Buyers with fraud_score >= cap are excluded from threshold auto-approval.
    pub fn set_auto_approve_fraud_score_cap(env: Env, admin: Address, cap: u32) {
        Self::require_admin(&env, &admin);

        env.storage()
            .instance()
            .set(&DataKey::AutoApproveFraudScoreCap, &cap);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Get the fraud score cap for auto-approval. Returns u32::MAX if not set (no cap).
    pub fn get_auto_approve_fraud_score_cap(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::AutoApproveFraudScoreCap)
            .unwrap_or(u32::MAX)
    }

    /// Get the fraud score for a buyer.
    pub fn get_fraud_score(env: Env, buyer: Address) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::FraudScore(buyer))
            .unwrap_or(0)
    }

    /// Manually reset a buyer's fraud score. Admin only.
    pub fn reset_fraud_score(env: Env, admin: Address, buyer: Address) {
        Self::require_admin(&env, &admin);

        let current_score = Self::get_fraud_score(env.clone(), buyer.clone());
        if current_score == 0 {
            return; // Nothing to reset
        }

        env.storage()
            .instance()
            .set(&DataKey::FraudScore(buyer.clone()), &0u32);
        env.storage().instance().set(
            &DataKey::FraudScoreLastUpdate(buyer.clone()),
            &env.ledger().timestamp(),
        );

        events::emit_fraud_score_reset(&env, buyer, admin);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Apply time-based decay to a buyer's fraud score.
    /// Called internally when the decay interval has elapsed.
    fn apply_fraud_score_decay(env: &Env, buyer: &Address) {
        let decay_interval: u64 = env
            .storage()
            .instance()
            .get(&DataKey::FraudScoreDecayInterval)
            .unwrap_or(30 * 24 * 60 * 60); // default 30 days

        let last_update: u64 = env
            .storage()
            .instance()
            .get(&DataKey::FraudScoreLastUpdate(buyer.clone()))
            .unwrap_or(0);

        if last_update == 0 {
            return; // No score to decay
        }

        let now = env.ledger().timestamp();
        if now - last_update < decay_interval {
            return; // Not enough time has passed
        }

        let current_score = Self::get_fraud_score(env.clone(), buyer.clone());
        if current_score == 0 {
            return;
        }

        // Decay by 1 point
        let new_score = current_score.saturating_sub(1);
        env.storage()
            .instance()
            .set(&DataKey::FraudScore(buyer.clone()), &new_score);
        env.storage()
            .instance()
            .set(&DataKey::FraudScoreLastUpdate(buyer.clone()), &now);

        events::emit_fraud_score_decay_applied(&env, buyer.clone(), current_score, new_score);
    }

    /// Increment fraud score for a buyer. Called on specific events.
    fn increment_fraud_score(env: &Env, buyer: &Address, reason: Symbol) {
        // Apply decay first
        Self::apply_fraud_score_decay(env, buyer);

        let current_score = Self::get_fraud_score(env.clone(), buyer.clone());
        let new_score = current_score.saturating_add(1);

        env.storage()
            .instance()
            .set(&DataKey::FraudScore(buyer.clone()), &new_score);
        env.storage().instance().set(
            &DataKey::FraudScoreLastUpdate(buyer.clone()),
            &env.ledger().timestamp(),
        );

        events::emit_fraud_score_updated(&env, buyer.clone(), new_score, reason.clone());

        // Check if buyer should be blocked
        let threshold = Self::get_fraud_score_block_threshold(env.clone());
        if new_score >= threshold {
            events::emit_buyer_blocked_for_fraud(&env, buyer.clone(), new_score, threshold);
        }
    }

    /// Decrement fraud score for a buyer. Called on positive events.
    fn decrement_fraud_score(env: &Env, buyer: &Address) {
        // Apply decay first
        Self::apply_fraud_score_decay(env, buyer);

        let current_score = Self::get_fraud_score(env.clone(), buyer.clone());
        if current_score == 0 {
            return;
        }

        let new_score = current_score.saturating_sub(1);
        env.storage()
            .instance()
            .set(&DataKey::FraudScore(buyer.clone()), &new_score);
        env.storage().instance().set(
            &DataKey::FraudScoreLastUpdate(buyer.clone()),
            &env.ledger().timestamp(),
        );

        events::emit_fraud_score_updated(
            &env,
            buyer.clone(),
            new_score,
            Symbol::new(env, "approved"),
        );
    }

    /// Check if a buyer is blocked from requesting refunds.
    fn is_buyer_blocked(env: &Env, buyer: &Address) -> bool {
        let score = Self::get_fraud_score(env.clone(), buyer.clone());
        let threshold = Self::get_fraud_score_block_threshold(env.clone());
        score >= threshold
    }

    // -------------------------------------------------------------------------
    // #157: Structured Refund Reason Codes
    // -------------------------------------------------------------------------

    /// Get refund IDs for a merchant filtered by reason code, with pagination.
    /// reason_code: 0=Defective, 1=NotDelivered, 2=DuplicateCharge, 3=Unauthorized, 4=Other
    pub fn get_refunds_by_reason(
        env: Env,
        merchant: Address,
        reason_code: u32,
        page: u32,
        page_size: u32,
    ) -> Vec<u32> {
        if reason_code > 4 {
            panic!("Invalid reason code: must be 0-4");
        }
        let key = DataKey::ReasonCodeRefunds(merchant, reason_code);
        let all: Vec<u32> = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or(Vec::new(&env));
        let total = all.len();
        let start = (page * page_size).min(total);
        let end = (start + page_size).min(total);
        let mut result = Vec::new(&env);
        for i in start..end {
            result.push_back(all.get(i).unwrap());
        }
        result
    }

    /// Get the count of refunds for a merchant + reason_code combination.
    pub fn get_reason_code_count(env: Env, merchant: Address, reason_code: u32) -> u32 {
        if reason_code > 4 {
            panic!("Invalid reason code: must be 0-4");
        }
        env.storage()
            .persistent()
            .get(&DataKey::ReasonCodeCount(merchant, reason_code))
            .unwrap_or(0)
    }

    // -------------------------------------------------------------------------
    // #158: Auto-Reject Stale Refund Requests
    // -------------------------------------------------------------------------

    /// Auto-reject a refund that has been sitting in Requested status beyond the idle window.
    /// Callable by anyone. Returns escrowed funds to customer.
    pub fn auto_reject_stale_refund(env: Env, refund_id: u32) {
        Self::require_not_paused(&env);

        let mut refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");

        if refund.status != RefundStatus::Requested {
            panic!("Refund is not in requested status");
        }

        let auto_reject_window: u64 = env
            .storage()
            .instance()
            .get(&DataKey::AutoRejectWindow)
            .expect("Auto-reject window not configured");

        let extension: u64 = env
            .storage()
            .persistent()
            .get(&DataKey::RefundDeadlineExtension(refund_id))
            .unwrap_or(0);

        let deadline = refund.requested_at + auto_reject_window + extension;
        let now = env.ledger().timestamp();

        if now <= deadline {
            panic!("Auto-reject window has not elapsed");
        }

        let elapsed_seconds = now - refund.requested_at;

        // Return escrowed funds to customer
        let client = token::Client::new(&env, &refund.token);
        client.transfer(
            &env.current_contract_address(),
            &Self::refund_recipient(&refund),
            &refund.amount,
        );

        refund.status = RefundStatus::Rejected;
        refund.rejected_at = Some(now);

        env.storage()
            .persistent()
            .set(&DataKey::Refund(refund_id), &refund);
        env.storage().persistent().extend_ttl(
            &DataKey::Refund(refund_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        // #583: Auto-reject after idle window = merchant missed the deadline.
        Self::record_sla_missed(&env, &refund.merchant);

        // #164: Remove from pending queue
        Self::remove_from_pending_queue(&env, refund_id);

        // Update fraud score: increment on auto-rejected refund (+1)
        Self::increment_fraud_score(&env, &refund.customer, Symbol::new(&env, "auto_rejected"));

        Self::update_stats_on_reject(&env, &refund.merchant);

        events::emit_refund_auto_rejected(&env, refund_id, elapsed_seconds);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Extend the auto-reject deadline for a specific refund. Admin only.
    pub fn extend_refund_deadline(env: Env, admin: Address, refund_id: u32, extra_seconds: u64) {
        Self::require_admin(&env, &admin);

        let refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");

        if refund.status != RefundStatus::Requested {
            panic!("Refund is not in requested status");
        }

        let key = DataKey::RefundDeadlineExtension(refund_id);
        let current_extension: u64 = env.storage().persistent().get(&key).unwrap_or(0);

        env.storage()
            .persistent()
            .set(&key, &(current_extension + extra_seconds));
        env.storage().persistent().extend_ttl(
            &key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Get the configured auto-reject window in seconds.
    pub fn get_auto_reject_window(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&DataKey::AutoRejectWindow)
            .expect("Auto-reject window not configured")
    }

    // -------------------------------------------------------------------------
    // #159: Customer Refund Appeal After Merchant Rejection
    // -------------------------------------------------------------------------

    /// Appeal a rejected refund. Only the original customer can call this,
    /// within the configured appeal window after rejection.
    pub fn appeal_refund(env: Env, customer: Address, refund_id: u32) {
        Self::require_not_paused(&env);
        customer.require_auth();

        let mut refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");

        // #1176: A revoked approval can be appealed like a rejection.
        if refund.status != RefundStatus::Rejected
            && refund.status != RefundStatus::ApprovalRevoked
        {
            panic!("Appeal only allowed from Rejected status");
        }

        if refund.customer != customer {
            panic!("Only the original customer can appeal");
        }

        let appeal_window: u64 = env
            .storage()
            .instance()
            .get(&DataKey::AppealWindow)
            .expect("Appeal window not configured");

        let rejected_at = refund.rejected_at.expect("Rejection timestamp missing");
        let now = env.ledger().timestamp();

        if now > rejected_at + appeal_window {
            panic!("Appeal window has expired");
        }

        // #1282: Collect the appeal fee up front. It is refunded by
        // `resolve_appeal` if the appeal succeeds, otherwise forfeited.
        if let Some((fee_token, fee_amount)) = env
            .storage()
            .instance()
            .get::<DataKey3, (Address, i128)>(&DataKey3::AppealFee)
        {
            if fee_amount > 0 {
                token::Client::new(&env, &fee_token).transfer(
                    &customer,
                    &env.current_contract_address(),
                    &fee_amount,
                );
                env.storage().persistent().set(
                    &DataKey3::AppealFeePaid(refund_id),
                    &(fee_token.clone(), fee_amount),
                );
                env.storage().persistent().extend_ttl(
                    &DataKey3::AppealFeePaid(refund_id),
                    PERSISTENT_LIFETIME_THRESHOLD,
                    PERSISTENT_BUMP_AMOUNT,
                );
                events::emit_appeal_fee_collected(&env, refund_id, fee_token, fee_amount);
            }
        }

        refund.status = RefundStatus::UnderAppeal;

        env.storage()
            .persistent()
            .set(&DataKey::Refund(refund_id), &refund);
        env.storage().persistent().extend_ttl(
            &DataKey::Refund(refund_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        // Lock the disputed amount in the merchant's reserve so it cannot be
        // withdrawn while the appeal is pending.
        let locked = Self::lock_reserve_for_appeal(&env, &refund);
        if locked > 0 {
            events::emit_reserve_locked_for_appeal(
                &env,
                refund_id,
                refund.merchant.clone(),
                locked,
            );
        }

        events::emit_refund_appealed(&env, refund_id, customer);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Resolve a refund appeal. Admin only.
    /// If approved: transfers funds to customer (processed).
    /// If rejected: final rejection, funds returned to customer, no further appeal.
    pub fn resolve_appeal(env: Env, admin: Address, refund_id: u32, approve: bool) {
        Self::require_not_paused(&env);
        Self::require_admin(&env, &admin);

        let mut refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");

        if refund.status != RefundStatus::UnderAppeal {
            panic!("Refund is not under appeal");
        }

        let now = env.ledger().timestamp();
        let client = token::Client::new(&env, &refund.token);

        if approve {
            let fee_bps: u32 = env
                .storage()
                .instance()
                .get(&DataKey::RefundFeeBps)
                .unwrap_or(0);

            let fee_amount = if fee_bps > 0 {
                (refund.amount as u128 * fee_bps as u128 / 10_000) as i128
            } else {
                0
            };

            let customer_amount = refund.amount - fee_amount;

            if customer_amount > 0 {
                client.transfer(
                    &env.current_contract_address(),
                    &Self::refund_recipient(&refund),
                    &customer_amount,
                );
            }

            if fee_amount > 0 {
                if let Some(fee_recipient) = Self::processing_fee_destination(&env) {
                    client.transfer(&env.current_contract_address(), &fee_recipient, &fee_amount);
                    events::emit_refund_fee_collected(&env, refund_id, fee_amount);
                }
            }

            // Update cumulative refunded amount
            let already_refunded: i128 = env
                .storage()
                .persistent()
                .get(&DataKey::RefundedAmount(refund.payment_id))
                .unwrap_or(0);
            let new_total = already_refunded + refund.amount;
            env.storage()
                .persistent()
                .set(&DataKey::RefundedAmount(refund.payment_id), &new_total);
            env.storage().persistent().extend_ttl(
                &DataKey::RefundedAmount(refund.payment_id),
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );

            refund.status = RefundStatus::Processed;
            refund.processed_at = Some(now);
            refund.fee_amount = if fee_amount > 0 {
                Some(fee_amount)
            } else {
                None
            };

            Self::update_stats_on_process(&env, &refund.merchant, refund.amount);

            // Customer won: the funds locked in the merchant reserve are paid out.
            let paid_out = Self::settle_appeal_lock(&env, &refund, true);
            if paid_out > 0 {
                events::emit_appeal_reserve_paid_out(
                    &env,
                    refund_id,
                    refund.merchant.clone(),
                    Self::refund_recipient(&refund),
                    paid_out,
                );
            }
        } else {
            // Final rejection — return escrowed funds to customer
            client.transfer(
                &env.current_contract_address(),
                &Self::refund_recipient(&refund),
                &refund.amount,
            );

            refund.status = RefundStatus::Rejected;
            refund.rejected_at = Some(now);

            Self::update_stats_on_reject(&env, &refund.merchant);

            // Appeal failed: the merchant's locked reserve is released.
            let released = Self::settle_appeal_lock(&env, &refund, false);
            if released > 0 {
                events::emit_appeal_reserve_released(
                    &env,
                    refund_id,
                    refund.merchant.clone(),
                    released,
                );
            }
        }

        // #1282: Appeal fee is refunded to the customer if the appeal succeeded,
        // otherwise forfeited to the fee recipient (treasury).
        if let Some((fee_token, fee_amount)) = env
            .storage()
            .persistent()
            .get::<DataKey3, (Address, i128)>(&DataKey3::AppealFeePaid(refund_id))
        {
            env.storage()
                .persistent()
                .remove(&DataKey3::AppealFeePaid(refund_id));

            let fee_client = token::Client::new(&env, &fee_token);
            let recipient = if approve {
                Some(refund.customer.clone())
            } else {
                env.storage()
                    .instance()
                    .get::<DataKey, Address>(&DataKey::FeeRecipient)
            };

            if let Some(recipient) = recipient {
                fee_client.transfer(&env.current_contract_address(), &recipient, &fee_amount);
                events::emit_appeal_fee_settled(
                    &env,
                    refund_id,
                    fee_token,
                    fee_amount,
                    approve,
                );
            }
        }

        env.storage()
            .persistent()
            .set(&DataKey::Refund(refund_id), &refund);
        env.storage().persistent().extend_ttl(
            &DataKey::Refund(refund_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_appeal_resolved(&env, refund_id, approve);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Get the configured appeal window in seconds.
    pub fn get_appeal_window(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&DataKey::AppealWindow)
            .expect("Appeal window not configured")
    }

    /// #1282: Admin sets the fee (in `fee_token`) a customer pays to appeal.
    /// Refunded if the appeal succeeds, forfeited to the fee recipient otherwise.
    /// `amount = 0` disables the fee. Requires a fee recipient when enabled.
    pub fn set_appeal_fee(env: Env, admin: Address, fee_token: Address, amount: i128) {
        Self::require_admin(&env, &admin);
        if amount < 0 {
            panic!("Appeal fee cannot be negative");
        }
        if amount > 0 && !env.storage().instance().has(&DataKey::FeeRecipient) {
            panic!("Fee recipient must be set before enabling appeal fee");
        }
        env.storage()
            .instance()
            .set(&DataKey3::AppealFee, &(fee_token, amount));
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// #1282: Get the configured appeal fee as `(token, amount)`, if any.
    pub fn get_appeal_fee(env: Env) -> Option<(Address, i128)> {
        env.storage().instance().get(&DataKey3::AppealFee)
    }

    // -------------------------------------------------------------------------
    // #164: Paginated Admin Refund Queue View
    // -------------------------------------------------------------------------

    /// Get paginated list of pending (Requested) refund IDs.
    /// page_size is capped at 50. Returns (refund_ids, total, has_more).
    pub fn get_pending_refund_queue(env: Env, page: u32, page_size: u32) -> (Vec<u32>, u32, bool) {
        let effective_size = page_size.min(50);
        let queue: Vec<u32> = env
            .storage()
            .persistent()
            .get(&DataKey::PendingRefundQueue)
            .unwrap_or(Vec::new(&env));
        let total = queue.len();
        let start = (page * effective_size).min(total);
        let end = (start + effective_size).min(total);
        let mut result = Vec::new(&env);
        for i in start..end {
            result.push_back(queue.get(i).unwrap());
        }
        let has_more = end < total;
        (result, total, has_more)
    }

    /// Get the count of pending (Requested) refunds in the queue.
    pub fn get_pending_refund_count(env: Env) -> u32 {
        let queue: Vec<u32> = env
            .storage()
            .persistent()
            .get(&DataKey::PendingRefundQueue)
            .unwrap_or(Vec::new(&env));
        queue.len()
    }

    /// Register a refund from the escrow contract. Only callable by the configured escrow contract.
    /// Creates a refund record in Processed status (no approval needed).
    pub fn register_escrow_refund(
        env: Env,
        escrow_id: u32,
        buyer: Address,
        seller: Address,
        amount: i128,
        token: Address,
    ) -> u32 {
        Self::require_not_paused(&env);

        // Verify caller is the configured escrow contract
        let escrow_contract_addr: Option<Address> = env
            .storage()
            .instance()
            .get(&DataKey::EscrowContractAddress);

        if let Some(escrow_addr) = escrow_contract_addr {
            if env.current_contract_address() != escrow_addr {
                panic!("Only escrow contract can register escrow refunds");
            }
        } else {
            panic!("Escrow contract not configured");
        }

        if amount <= 0 {
            panic!("Refund amount must be positive");
        }

        let refund_id = Self::next_refund_id(&env);
        let now = env.ledger().timestamp();

        // Use the provided seller as the merchant for escrow refunds
        let merchant = seller;

        let refund = Refund {
            id: refund_id,
            payment_id: 0, // No payment_id for escrow refunds
            customer: buyer.clone(),
            merchant: merchant.clone(),
            amount,
            token: token.clone(),
            status: RefundStatus::Processed,
            reason: String::from_str(&env, "escrow_refund"),
            reason_code: 4, // Other
            requested_at: now,
            requested_ledger: env.ledger().sequence(),
            approved_at: Some(now),
            processed_at: Some(now),
            rejected_at: None,
            auto_approved_source: None,
            escrow_id: Some(escrow_id),
            fee_amount: None,
            priority: Priority::Medium,
            merch_response_deadline: 0,
            evidence_submitted: false,
            primary_review_deadline_ledger: 0,
            senior_review_deadline_ledger: 0,
            origin_contract: None,
            auto_approval_deadline_ledger: 0,
            extension_requested: false,
            restocking_fee: 0,
            destination: None,
        };

        env.storage()
            .persistent()
            .set(&DataKey::Refund(refund_id), &refund);
        env.storage().persistent().extend_ttl(
            &DataKey::Refund(refund_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        Self::append_index(&env, &DataKey::CustomerRefunds(buyer.clone()), refund_id);

        events::emit_escrow_refund_registered(&env, refund_id, escrow_id, buyer, amount);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);

        refund_id
    }

    /// Get global refund statistics.
    pub fn get_global_refund_stats(env: &Env) -> RefundStats {
        env.storage()
            .instance()
            .get(&DataKey::GlobalRefundStats)
            .unwrap_or(RefundStats {
                total_requested: 0,
                total_approved: 0,
                total_rejected: 0,
                total_processed: 0,
                total_amount_refunded: 0,
            })
    }

    /// Get per-merchant refund statistics.
    pub fn get_merchant_refund_stats(env: &Env, merchant: Address) -> RefundStats {
        env.storage()
            .persistent()
            .get(&DataKey::MerchantRefundStats(merchant))
            .unwrap_or(RefundStats {
                total_requested: 0,
                total_approved: 0,
                total_rejected: 0,
                total_processed: 0,
                total_amount_refunded: 0,
            })
    }

    /// Get refund statistics scoped to a single merchant (#584). Alias of
    /// `get_merchant_refund_stats` under the name used by merchant dashboards
    /// and buyer-trust-tier/abuse-scoring consumers.
    pub fn get_refund_stats_by_merchant(env: &Env, merchant: Address) -> RefundStats {
        Self::get_merchant_refund_stats(env, merchant)
    }

    /// #583: Get a merchant's refund SLA.
    /// Returns `(avg_ledgers, max_ledgers, responded, missed)`.
    /// `avg_ledgers` is the average response time in ledgers across responded
    /// (non-auto-approved) refunds. `responded` counts merchant actions
    /// (approve/reject/counter-offer). `missed` counts deadlines exceeded.
    /// Auto-approved requests are tracked separately in `auto_approved_count`
    /// (internal) and do not affect `avg_ledgers`/`max_ledgers`/`responded`.
    pub fn get_merchant_refund_sla(env: &Env, merchant: Address) -> (u32, u32, u32, u32) {
        let sla: MerchantRefundSLA = env
            .storage()
            .persistent()
            .get(&DataKey2::MerchantRefundSLA(merchant.clone()))
            .unwrap_or(MerchantRefundSLA {
                total_response_ledgers: 0,
                responded_count: 0,
                max_response_ledgers: 0,
                missed_count: 0,
                auto_approved_count: 0,
            });

        let avg_ledgers = if sla.responded_count > 0 {
            (sla.total_response_ledgers / sla.responded_count as u64) as u32
        } else {
            0
        };
        (
            avg_ledgers,
            sla.max_response_ledgers,
            sla.responded_count,
            sla.missed_count,
        )
    }

    /// #1276: A merchant's refund activity over the inclusive ledger window
    /// `[from_ledger, to_ledger]`. Returns `(refund_count, payment_count, rate_bps)`:
    /// refunds requested in the window, payments created in the window, and
    /// `refund_count * 10_000 / payment_count` (0 when there are no payments).
    /// The rate is not capped at 10_000: refunds may target earlier payments.
    /// The window may span at most `MAX_REFUND_RATE_WINDOW_LEDGERS` ledgers.
    pub fn get_merchant_refund_rate(
        env: Env,
        merchant: Address,
        from_ledger: u32,
        to_ledger: u32,
    ) -> (u32, u32, u32) {
        if from_ledger > to_ledger {
            panic!("InvalidLedgerRange");
        }
        if to_ledger - from_ledger > MAX_REFUND_RATE_WINDOW_LEDGERS {
            panic!("LedgerRangeTooLarge");
        }

        let ids: Vec<u32> = env
            .storage()
            .persistent()
            .get(&DataKey::MerchantRefunds(merchant.clone()))
            .unwrap_or(Vec::new(&env));
        let refund_count = Self::merchant_refund_lower_bound(&env, &ids, to_ledger as u64 + 1)
            - Self::merchant_refund_lower_bound(&env, &ids, from_ledger as u64);

        let payment_addr: Address = env
            .storage()
            .instance()
            .get(&DataKey::PaymentContractAddress)
            .expect("Payment contract not configured");
        let payment_count = payment_contract::PaymentContractClient::new(&env, &payment_addr)
            .get_merchant_payments_in_range(&merchant, &from_ledger, &to_ledger);

        let rate_bps = if payment_count == 0 {
            0
        } else {
            let bps = refund_count as u64 * 10_000 / payment_count as u64;
            u32::try_from(bps).unwrap_or(u32::MAX)
        };
        (refund_count, payment_count, rate_bps)
    }

    /// Update the refund fee in basis points. Admin only. Max 200 bps (2%).
    pub fn update_refund_fee(env: Env, admin: Address, new_fee_bps: u32) {
        Self::require_admin(&env, &admin);

        if new_fee_bps > 200 {
            panic!("Refund fee cannot exceed 200 basis points (2%)");
        }

        env.storage()
            .instance()
            .set(&DataKey::RefundFeeBps, &new_fee_bps);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Get the current refund fee in basis points.
    pub fn get_refund_fee(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::RefundFeeBps)
            .unwrap_or(0)
    }

    /// Get the fee recipient address.
    pub fn get_fee_recipient(env: Env) -> Option<Address> {
        env.storage().instance().get(&DataKey::FeeRecipient)
    }

    /// Admin: set (or clear) where refund fees are sent. Point this at the
    /// `ahjoor-treasury` contract to pool fees with the rest of the protocol.
    pub fn set_fee_recipient(env: Env, admin: Address, recipient: Option<Address>) {
        Self::require_admin(&env, &admin);
        match recipient {
            Some(r) => env.storage().instance().set(&DataKey::FeeRecipient, &r),
            None => env.storage().instance().remove(&DataKey::FeeRecipient),
        }
    }

    /// Get the optional treasury address that receives refund processing fees.
    pub fn get_treasury(env: Env) -> Option<Address> {
        env.storage().instance().get(&DataKey3::Treasury)
    }

    /// #1274: Admin: set (or clear) the `ahjoor-treasury` address. When set, refund
    /// processing fees are sent to it instead of the fee recipient; when unset,
    /// fees go to the fee recipient as before.
    pub fn set_treasury(env: Env, admin: Address, treasury: Option<Address>) {
        Self::require_admin(&env, &admin);
        match treasury {
            Some(t) => env.storage().instance().set(&DataKey3::Treasury, &t),
            None => env.storage().instance().remove(&DataKey3::Treasury),
        }
    }

    /// Get the configured dispute window in seconds.
    pub fn get_dispute_window(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&DataKey::DisputeWindow)
            .expect("Dispute window not configured")
    }

    /// Admin sets the dispute window in seconds. Rejects values below
    /// `MIN_DISPUTE_WINDOW_SECONDS` (#582), which would otherwise let
    /// `auto_approve_refund` bypass the intended merchant review period.
    pub fn set_dispute_window(env: Env, admin: Address, dispute_window: u64) {
        Self::require_admin(&env, &admin);
        if dispute_window < MIN_DISPUTE_WINDOW_SECONDS {
            panic!("DisputeWindowBelowMinimum");
        }
        env.storage()
            .instance()
            .set(&DataKey::DisputeWindow, &dispute_window);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Get refund details
    pub fn get_refund(env: Env, refund_id: u32) -> Refund {
        env.storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found")
    }

    /// Get refunds by customer with pagination.
    pub fn get_refunds_by_customer(
        env: Env,
        customer: Address,
        limit: u32,
        offset: u32,
    ) -> Vec<u32> {
        Self::paginate(&env, &DataKey::CustomerRefunds(customer), limit, offset)
    }

    /// Get refunds by merchant with pagination.
    pub fn get_refunds_by_merchant(
        env: Env,
        merchant: Address,
        limit: u32,
        offset: u32,
    ) -> Vec<u32> {
        Self::paginate(&env, &DataKey::MerchantRefunds(merchant), limit, offset)
    }

    /// Get the remaining refundable amount for a payment (excluding any shipping
    /// the merchant policy marks non-refundable).
    pub fn get_refundable_remaining(env: Env, payment_id: u32) -> i128 {
        let payment_contract_addr: Address = env
            .storage()
            .instance()
            .get(&DataKey::PaymentContractAddress)
            .expect("Payment contract not configured");
        let payment_client =
            payment_contract::PaymentContractClient::new(&env, &payment_contract_addr);
        let payment = payment_client
            .try_get_payment(&payment_id)
            .unwrap_or_else(|_| panic!("PaymentContractError: payment not found"))
            .unwrap_or_else(|_| panic!("PaymentContractError: payment not found"));
        let already_refunded: i128 = env
            .storage()
            .persistent()
            .get(&DataKey::RefundedAmount(payment_id))
            .unwrap_or(0);
        let shipping_excluded = Self::shipping_excluded(&env, &payment.merchant, payment_id);
        payment.amount - shipping_excluded - already_refunded
    }

    /// Records the shipping amount charged on `payment_id`. Only the payment's
    /// merchant may set it; `0` clears it. Must not exceed the payment amount.
    pub fn set_payment_shipping_amount(
        env: Env,
        merchant: Address,
        payment_id: u32,
        shipping_amount: i128,
    ) {
        Self::require_not_paused(&env);
        merchant.require_auth();

        let payment_contract_addr: Address = env
            .storage()
            .instance()
            .get(&DataKey::PaymentContractAddress)
            .expect("Payment contract not configured");
        let payment_client =
            payment_contract::PaymentContractClient::new(&env, &payment_contract_addr);
        let payment = payment_client
            .try_get_payment(&payment_id)
            .unwrap_or_else(|_| panic!("PaymentContractError: payment not found"))
            .unwrap_or_else(|_| panic!("PaymentContractError: payment not found"));
        if payment.merchant != merchant {
            panic!("Only the payment's merchant can set shipping");
        }
        if shipping_amount < 0 || shipping_amount > payment.amount {
            panic!("Shipping amount must be between 0 and the payment amount");
        }

        let key = DataKey3::PaymentShippingAmount(payment_id);
        if shipping_amount == 0 {
            env.storage().persistent().remove(&key);
        } else {
            env.storage().persistent().set(&key, &shipping_amount);
            env.storage().persistent().extend_ttl(
                &key,
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );
        }

        events::emit_payment_shipping_set(&env, payment_id, merchant, shipping_amount);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Shipping amount recorded for `payment_id` (0 if none).
    pub fn get_payment_shipping_amount(env: Env, payment_id: u32) -> i128 {
        env.storage()
            .persistent()
            .get(&DataKey3::PaymentShippingAmount(payment_id))
            .unwrap_or(0)
    }

    /// Merchant policy: when `non_refundable` is true, the recorded shipping on
    /// the merchant's payments is withheld from every refund.
    pub fn set_shipping_non_refundable(env: Env, merchant: Address, non_refundable: bool) {
        Self::require_not_paused(&env);
        merchant.require_auth();

        let key = DataKey3::ShippingNonRefundable(merchant.clone());
        if non_refundable {
            env.storage().persistent().set(&key, &true);
            env.storage().persistent().extend_ttl(
                &key,
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );
        } else {
            env.storage().persistent().remove(&key);
        }

        events::emit_shipping_non_refundable_set(&env, merchant, non_refundable);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Whether the merchant withholds shipping from refunds (default false).
    pub fn get_shipping_non_refundable(env: Env, merchant: Address) -> bool {
        env.storage()
            .persistent()
            .get(&DataKey3::ShippingNonRefundable(merchant))
            .unwrap_or(false)
    }

    /// Quotes a refund of `amount` on `payment_id`, showing the shipping the
    /// merchant policy excludes and the amount a request would actually be capped to.
    /// Tier limits are enforced separately at request time and are not reflected here.
    pub fn quote_refund(env: Env, payment_id: u32, amount: i128) -> RefundQuote {
        let payment_contract_addr: Address = env
            .storage()
            .instance()
            .get(&DataKey::PaymentContractAddress)
            .expect("Payment contract not configured");
        let payment_client =
            payment_contract::PaymentContractClient::new(&env, &payment_contract_addr);
        let payment = payment_client
            .try_get_payment(&payment_id)
            .unwrap_or_else(|_| panic!("PaymentContractError: payment not found"))
            .unwrap_or_else(|_| panic!("PaymentContractError: payment not found"));
        let already_refunded: i128 = env
            .storage()
            .persistent()
            .get(&DataKey::RefundedAmount(payment_id))
            .unwrap_or(0);

        let shipping_amount = Self::get_payment_shipping_amount(env.clone(), payment_id);
        let shipping_excluded = Self::shipping_excluded(&env, &payment.merchant, payment_id);
        let refundable_remaining = (payment.amount - shipping_excluded - already_refunded).max(0);
        RefundQuote {
            requested_amount: amount,
            shipping_amount,
            shipping_excluded,
            refundable_remaining,
            quoted_amount: amount.min(refundable_remaining),
        }
    }

    /// Shipping withheld from refunds on `payment_id`: the recorded shipping when
    /// the merchant marks shipping non-refundable, otherwise 0.
    fn shipping_excluded(env: &Env, merchant: &Address, payment_id: u32) -> i128 {
        if !Self::get_shipping_non_refundable(env.clone(), merchant.clone()) {
            return 0;
        }
        Self::get_payment_shipping_amount(env.clone(), payment_id)
    }

    /// Get all refund IDs for a given payment ID.
    pub fn get_refunds_by_payment(env: Env, payment_id: u32) -> Vec<u32> {
        env.storage()
            .persistent()
            .get(&DataKey::PaymentRefunds(payment_id))
            .unwrap_or(Vec::new(&env))
    }

    /// Get refund counter
    pub fn get_refund_counter(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::RefundCounter)
            .unwrap_or(0)
    }

    /// Get admin address
    pub fn get_admin(env: Env) -> Address {
        env.storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Not initialized")
    }

    /// Get the configured payment contract address (#64).
    pub fn get_payment_contract(env: Env) -> Address {
        env.storage()
            .instance()
            .get(&DataKey::PaymentContractAddress)
            .expect("Payment contract not configured")
    }

    /// Get the maximum batch size for batch refund operations.
    /// Returns the configured max batch size or the default if not set.
    pub fn get_max_batch_size(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::MaxBatchSize)
            .unwrap_or(DEFAULT_MAX_BATCH_SIZE)
    }

    /// Upgrade this contract's WASM code. Admin only.
    pub fn upgrade(env: Env, admin: Address, new_wasm_hash: BytesN<32>) {
        admin.require_auth();

        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Not initialized");
        if admin != stored_admin {
            panic!("Only admin can upgrade contract");
        }

        let old_version = Self::get_or_init_version(&env);
        env.deployer().update_current_contract_wasm(new_wasm_hash);

        let new_version = old_version.checked_add(1).expect("Version overflow");
        env.storage()
            .instance()
            .set(&DataKey::ContractVersion, &new_version);

        events::emit_contract_upgraded(&env, old_version, new_version, admin);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Run one-time migration logic for the current version. Admin only.
    pub fn migrate(env: Env, admin: Address) {
        admin.require_auth();

        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Not initialized");
        if admin != stored_admin {
            panic!("Only admin can migrate contract");
        }

        let version = Self::get_or_init_version(&env);
        if env
            .storage()
            .instance()
            .get(&DataKey::MigrationCompleted(version))
            .unwrap_or(false)
        {
            panic!("Migration already completed for this version");
        }

        env.storage()
            .instance()
            .set(&DataKey::MigrationCompleted(version), &true);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Returns the current contract version.
    pub fn get_version(env: Env) -> u32 {
        Self::get_or_init_version(&env)
    }

    // --- Token Whitelist Integration ---

    // --- #1170: Refunds paid in a customer-preferred token ---

    /// Admin sets (or, with `None`, clears) the swap router used to pay
    /// refunds in a customer's preferred token. While no router is set,
    /// `request_refund_in_token` is rejected and pending preferred-token
    /// refunds are paid in their original token.
    pub fn set_swap_router(env: Env, admin: Address, router: Option<Address>) {
        Self::require_admin(&env, &admin);
        if let Some(r) = &router {
            if *r == env.current_contract_address() {
                panic!("InvalidSwapRouter");
            }
        }
        match router.clone() {
            Some(r) => env.storage().instance().set(&DataKey3::SwapRouter, &r),
            None => env.storage().instance().remove(&DataKey3::SwapRouter),
        }
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        events::emit_refund_swap_router_set(&env, router);
    }

    pub fn get_swap_router(env: Env) -> Option<Address> {
        env.storage().instance().get(&DataKey3::SwapRouter)
    }

    /// Admin sets the max slippage (bps, below the router's quote) a refund
    /// swap may incur. A whitelist swap-pair cap tightens it further.
    pub fn set_refund_swap_max_slippage_bps(env: Env, admin: Address, max_slippage_bps: u32) {
        Self::require_admin(&env, &admin);
        if max_slippage_bps >= 10_000 {
            panic!("InvalidMaxSlippageBps");
        }
        env.storage()
            .instance()
            .set(&DataKey3::RefundSwapMaxSlippageBps, &max_slippage_bps);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        events::emit_refund_swap_max_slippage_set(&env, max_slippage_bps);
    }

    pub fn get_refund_swap_max_slippage_bps(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey3::RefundSwapMaxSlippageBps)
            .unwrap_or(DEFAULT_REFUND_SWAP_MAX_SLIPPAGE_BPS)
    }

    /// Token the customer asked to be refunded in (None = the payment token).
    pub fn get_refund_preferred_token(env: Env, refund_id: u32) -> Option<Address> {
        env.storage()
            .persistent()
            .get(&DataKey3::RefundPreferredToken(refund_id))
    }

    /// What a processed refund actually delivered (None until processed via
    /// `process_refund` / `bulk_process_refunds`).
    pub fn get_refund_payout(env: Env, refund_id: u32) -> Option<RefundPayout> {
        env.storage()
            .persistent()
            .get(&DataKey3::RefundPayout(refund_id))
    }

    /// Set the token whitelist contract address (admin only)
    pub fn set_token_whitelist_contract(env: Env, admin: Address, whitelist_contract: Address) {
        Self::require_not_paused(&env);
        admin.require_auth();

        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Not initialized");
        if admin != stored_admin {
            panic!("Only admin can set token whitelist contract");
        }

        env.storage()
            .instance()
            .set(&DataKey::TokenWhitelistContract, &whitelist_contract);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Get the token whitelist contract address
    pub fn get_token_whitelist_contract(env: Env) -> Option<Address> {
        env.storage()
            .instance()
            .get(&DataKey::TokenWhitelistContract)
    }

    /// Check if a token is allowed via the whitelist contract.
    /// Delegates to contract-level allowlist first, then global whitelist.
    pub fn is_token_allowed(env: Env, token: Address) -> bool {
        if let Some(whitelist_contract) = env
            .storage()
            .instance()
            .get::<DataKey, Address>(&DataKey::TokenWhitelistContract)
        {
            let client = TokenWhitelistClient::new(&env, &whitelist_contract);
            client.is_token_allowed_for_contract(&env.current_contract_address(), &token)
        } else {
            true
        }
    }

    pub fn pause_contract(env: Env, admin: Address, reason: String) {
        Self::require_admin(&env, &admin);

        if Self::is_paused(env.clone()) {
            panic!("Contract already paused");
        }

        env.storage().instance().set(&DataKey::Paused, &true);
        env.storage().instance().set(&DataKey::PauseReason, &reason);

        events::emit_contract_paused(&env, admin, reason, env.ledger().timestamp());
    }

    pub fn resume_contract(env: Env, admin: Address) {
        Self::require_admin(&env, &admin);

        if !Self::is_paused(env.clone()) {
            panic!("Contract is not paused");
        }

        env.storage().instance().set(&DataKey::Paused, &false);
        env.storage().instance().remove(&DataKey::PauseReason);

        events::emit_contract_resumed(&env, admin, env.ledger().timestamp());
    }

    pub fn is_paused(env: Env) -> bool {
        env.storage()
            .instance()
            .get(&DataKey::Paused)
            .unwrap_or(false)
    }

    pub fn get_pause_reason(env: Env) -> String {
        env.storage()
            .instance()
            .get(&DataKey::PauseReason)
            .unwrap_or(String::from_str(&env, ""))
    }

    /// Admin: set (or clear) the global `ahjoor-pause-registry`. While the
    /// registry is paused, state changes are blocked here as well.
    pub fn set_pause_registry(env: Env, admin: Address, registry: Option<Address>) {
        Self::require_admin(&env, &admin);
        match registry {
            Some(r) => env.storage().instance().set(&DataKey3::PauseRegistry, &r),
            None => env.storage().instance().remove(&DataKey3::PauseRegistry),
        }
    }

    pub fn get_pause_registry(env: Env) -> Option<Address> {
        env.storage().instance().get(&DataKey3::PauseRegistry)
    }

    // --- Internal Helpers ---

    /// Address that receives funds for `refund`: the customer-designated
    /// destination if one was set, otherwise the paying customer.
    // --- #1171: SLA penalty on missed merchant response deadline ---

    /// Admin sets the penalty, in bps of the refund amount, paid from the
    /// merchant's reserve to the customer when a refund is auto-approved
    /// because the merchant missed the response deadline. Capped at
    /// `MAX_SLA_PENALTY_BPS`; 0 disables the penalty.
    pub fn set_sla_penalty_bps(env: Env, admin: Address, sla_penalty_bps: u32) {
        Self::require_not_paused(&env);
        Self::require_admin(&env, &admin);
        if sla_penalty_bps > MAX_SLA_PENALTY_BPS {
            panic!("SlaPenaltyBpsTooHigh");
        }
        env.storage()
            .instance()
            .set(&DataKey2::SlaPenaltyBps, &sla_penalty_bps);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        events::emit_sla_penalty_bps_set(&env, sla_penalty_bps);
    }

    pub fn get_sla_penalty_bps(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey2::SlaPenaltyBps)
            .unwrap_or(0)
    }

    /// Penalty paid to the customer for `refund_id` (0 if none).
    pub fn get_sla_penalty_paid(env: Env, refund_id: u32) -> i128 {
        env.storage()
            .persistent()
            .get(&DataKey2::RefundSlaPenaltyPaid(refund_id))
            .unwrap_or(0)
    }

    /// Pays `sla_penalty_bps` of the refund amount from the merchant reserve
    /// (in the reserve token) to the refund recipient. Merchants exempt from
    /// auto-approval are exempt from the penalty. If the reserve is short, the
    /// remaining balance is paid. Returns the amount paid.
    fn apply_sla_penalty(env: &Env, refund: &Refund) -> i128 {
        let exempt: bool = env
            .storage()
            .persistent()
            .get(&DataKey2::MerchantAutoApproveExempt(refund.merchant.clone()))
            .unwrap_or(false);
        if exempt {
            return 0;
        }
        let bps: u32 = env
            .storage()
            .instance()
            .get(&DataKey2::SlaPenaltyBps)
            .unwrap_or(0);
        if bps == 0 {
            return 0;
        }
        let token: Option<Address> = env.storage().instance().get(&DataKey2::ReserveToken);
        let token = match token {
            Some(t) => t,
            None => return 0,
        };
        let reserve_key = DataKey2::MerchantReserveBalance(refund.merchant.clone());
        let balance: i128 = env.storage().persistent().get(&reserve_key).unwrap_or(0);
        let available = (balance - Self::reserve_locked(env, &refund.merchant)).max(0);
        let penalty = (refund.amount as u128 * bps as u128 / 10_000) as i128;
        let paid = if penalty > available { available } else { penalty };
        if paid <= 0 {
            return 0;
        }
        env.storage()
            .persistent()
            .set(&reserve_key, &(balance - paid));
        env.storage().persistent().extend_ttl(
            &reserve_key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        let recipient = Self::refund_recipient(refund);
        token::Client::new(env, &token).transfer(
            &env.current_contract_address(),
            &recipient,
            &paid,
        );
        let paid_key = DataKey2::RefundSlaPenaltyPaid(refund.id);
        env.storage().persistent().set(&paid_key, &paid);
        env.storage().persistent().extend_ttl(
            &paid_key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        events::emit_sla_penalty_paid(env, refund.id, refund.merchant.clone(), recipient, paid);
        paid
    }

    // --- #1180: Line-item refunds ---

    /// Same preimage layout as the payments contract's `compute_invoice_hash`.
    fn compute_invoice_hash(env: &Env, proof: &InvoiceProof) -> BytesN<32> {
        let mut preimage = Bytes::new(env);
        preimage.extend_from_array(&(proof.line_items.len() as u32).to_be_bytes());
        for item in proof.line_items.iter() {
            preimage.append(&item.description.to_xdr(env));
            preimage.extend_from_array(&item.quantity.to_be_bytes());
            preimage.extend_from_array(&item.unit_price.to_be_bytes());
        }
        preimage.extend_from_array(&proof.tax_bps.to_be_bytes());
        preimage.append(&proof.currency_label.clone().to_xdr(env));
        env.crypto().sha256(&preimage).into()
    }

    fn validate_line_items(
        env: &Env,
        payment_client: &payment_contract::PaymentContractClient,
        payment_id: u32,
        indices: &Vec<u32>,
        proof: &InvoiceProof,
        amount: i128,
    ) {
        if indices.is_empty() {
            panic!("LineItemIndicesEmpty");
        }
        let committed = payment_client
            .get_invoice_hash(&payment_id)
            .unwrap_or_else(|| panic!("PaymentHasNoInvoice"));
        if Self::compute_invoice_hash(env, proof) != committed {
            panic!("InvalidLineItemProof");
        }
        let claimed: Vec<u32> = env
            .storage()
            .persistent()
            .get(&DataKey2::RefundedLineItems(payment_id))
            .unwrap_or_else(|| Vec::new(env));
        let mut subtotal: i128 = 0;
        for i in 0..indices.len() {
            let idx = indices.get(i).unwrap();
            if idx >= proof.line_items.len() {
                panic!("LineItemIndexOutOfRange");
            }
            for j in (i + 1)..indices.len() {
                if indices.get(j).unwrap() == idx {
                    panic!("DuplicateLineItemIndex");
                }
            }
            if claimed.contains(&idx) {
                panic!("LineItemAlreadyRefunded");
            }
            let item = proof.line_items.get(idx).unwrap();
            subtotal += (item.quantity as i128) * item.unit_price;
        }
        let total = subtotal + subtotal * proof.tax_bps as i128 / 10_000;
        if amount > total {
            panic!("AmountExceedsLineItemsTotal");
        }
    }

    fn record_line_items(env: &Env, payment_id: u32, refund_id: u32, indices: &Vec<u32>) {
        let claimed_key = DataKey2::RefundedLineItems(payment_id);
        let mut claimed: Vec<u32> = env
            .storage()
            .persistent()
            .get(&claimed_key)
            .unwrap_or_else(|| Vec::new(env));
        for idx in indices.iter() {
            claimed.push_back(idx);
        }
        env.storage().persistent().set(&claimed_key, &claimed);
        env.storage().persistent().extend_ttl(
            &claimed_key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        let refund_key = DataKey2::RefundLineItems(refund_id);
        env.storage().persistent().set(&refund_key, indices);
        env.storage().persistent().extend_ttl(
            &refund_key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        events::emit_refund_line_items_recorded(env, refund_id, payment_id, indices.clone());
    }

    /// #1274: Destination for refund processing fees: the treasury when set,
    /// otherwise the fee recipient (if any).
    fn processing_fee_destination(env: &Env) -> Option<Address> {
        env.storage()
            .instance()
            .get::<DataKey3, Address>(&DataKey3::Treasury)
            .or_else(|| {
                env.storage()
                    .instance()
                    .get::<DataKey, Address>(&DataKey::FeeRecipient)
            })
    }

    fn refund_recipient(refund: &Refund) -> Address {
        refund.destination.clone().unwrap_or(refund.customer.clone())
    }

    fn require_not_paused(env: &Env) {
        if env
            .storage()
            .instance()
            .get(&DataKey::Paused)
            .unwrap_or(false)
        {
            panic!("Contract is paused");
        }
        if ahjoor_common::pause_registry::is_globally_paused(
            env,
            env.storage().instance().get(&DataKey3::PauseRegistry),
        ) {
            panic!("Protocol is paused");
        }
    }

    fn require_admin(env: &Env, admin: &Address) {
        admin.require_auth();
        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Not initialized");
        if stored_admin != *admin {
            panic!("Only admin can manage pause state");
        }
    }

    /// Validates that a token is allowed via the whitelist contract
    fn require_token_allowed(env: &Env, token: &Address) {
        if let Some(whitelist_contract) = env
            .storage()
            .instance()
            .get::<DataKey, Address>(&DataKey::TokenWhitelistContract)
        {
            let client = TokenWhitelistClient::new(env, &whitelist_contract);
            if !client.is_token_allowed_for_contract(&env.current_contract_address(), token) {
                panic!("TokenNotAllowed");
            }
        }
    }

    /// #1170: Request-time checks for a preferred payout token.
    fn require_preferred_token_swappable(env: &Env, token_in: &Address, preferred: &Address) {
        Self::require_token_allowed(env, preferred);
        if let Some(whitelist_contract) = env
            .storage()
            .instance()
            .get::<DataKey, Address>(&DataKey::TokenWhitelistContract)
        {
            let wl = TokenWhitelistClient::new(env, &whitelist_contract);
            if !wl.is_swap_pair_allowed(token_in, preferred) {
                panic!("SwapPairNotAllowed");
            }
        }
        if !env.storage().instance().has(&DataKey3::SwapRouter) {
            panic!("SwapRouterNotConfigured");
        }
    }

    /// #1170: Swap `amount_in` of `token_in` (held by this contract) into
    /// `token_out`, delivered straight to `recipient`.
    ///
    /// Returns `Err(reason)` without moving any funds when the swap cannot be
    /// performed, so the caller can fall back to the original token. The
    /// slippage guard is `min_out = quote * (10_000 - max_slippage_bps) / 10_000`,
    /// enforced by the router and re-checked against the recipient's actual
    /// balance change; a router that reports success but under-delivers
    /// aborts the whole transaction (the refund stays Approved).
    fn swap_refund_payout(
        env: &Env,
        token_in: &Address,
        token_out: &Address,
        amount_in: i128,
        recipient: &Address,
    ) -> Result<i128, Symbol> {
        let router: Address = match env.storage().instance().get(&DataKey3::SwapRouter) {
            Some(r) => r,
            None => return Err(Symbol::new(env, "SwapRouterNotConfigured")),
        };

        let this = env.current_contract_address();
        let mut max_slippage_bps = Self::get_refund_swap_max_slippage_bps(env.clone());

        // Re-check the whitelist: the token or pair may have been removed
        // since the refund was requested.
        if let Some(whitelist_contract) = env
            .storage()
            .instance()
            .get::<DataKey, Address>(&DataKey::TokenWhitelistContract)
        {
            let wl = TokenWhitelistClient::new(env, &whitelist_contract);
            if !wl.is_token_allowed_for_contract(&this, token_out) {
                return Err(Symbol::new(env, "TokenNotAllowed"));
            }
            if !wl.is_swap_pair_allowed(token_in, token_out) {
                return Err(Symbol::new(env, "SwapPairNotAllowed"));
            }
            if let Some(pair_max) = wl.get_swap_pair_max_slippage(token_in, token_out) {
                if pair_max < max_slippage_bps {
                    max_slippage_bps = pair_max;
                }
            }
        }

        let router_client = swap_router::SwapRouterClient::new(env, &router);
        let quoted = match router_client.try_quote(token_in, token_out, &amount_in) {
            Ok(Ok(q)) if q > 0 => q,
            _ => return Err(Symbol::new(env, "SwapQuoteFailed")),
        };
        let min_out = match quoted.checked_mul(10_000 - max_slippage_bps as i128) {
            Some(v) => v / 10_000,
            None => return Err(Symbol::new(env, "SwapQuoteFailed")),
        };
        if min_out <= 0 {
            return Err(Symbol::new(env, "SwapQuoteFailed"));
        }

        let in_client = token::Client::new(env, token_in);
        let out_client = token::Client::new(env, token_out);
        let recipient_before = out_client.balance(recipient);
        let seq = env.ledger().sequence();

        // One-ledger allowance; revoked right after the call either way.
        in_client.approve(&this, &router, &amount_in, &seq);
        let result =
            router_client.try_swap(&this, token_in, token_out, &amount_in, &min_out, recipient);
        in_client.approve(&this, &router, &0, &seq);

        if !matches!(result, Ok(Ok(_))) {
            return Err(Symbol::new(env, "SwapFailed"));
        }

        let received = out_client.balance(recipient) - recipient_before;
        if received < min_out {
            panic!("SlippageExceeded");
        }
        Ok(received)
    }

    fn append_index(env: &Env, key: &DataKey, refund_id: u32) {
        let mut ids: Vec<u32> = env.storage().persistent().get(key).unwrap_or(Vec::new(env));
        ids.push_back(refund_id);
        env.storage().persistent().set(key, &ids);
        env.storage().persistent().extend_ttl(
            key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
    }

    /// Smallest index `i` in `ids` whose refund was requested at ledger `>= target`, or
    /// `ids.len()`. Refund ids are appended in creation order, so `requested_ledger` is
    /// non-decreasing along the index.
    fn merchant_refund_lower_bound(env: &Env, ids: &Vec<u32>, target: u64) -> u32 {
        let (mut lo, mut hi) = (0u32, ids.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let refund: Refund = env
                .storage()
                .persistent()
                .get(&DataKey::Refund(ids.get(mid).unwrap()))
                .expect("Refund not found");
            if (refund.requested_ledger as u64) < target {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    }

    fn paginate(env: &Env, key: &DataKey, limit: u32, offset: u32) -> Vec<u32> {
        let all: Vec<u32> = env.storage().persistent().get(key).unwrap_or(Vec::new(env));
        let total = all.len();
        let start = offset.min(total);
        let end = (start + limit).min(total);
        let mut page = Vec::new(env);
        for i in start..end {
            page.push_back(all.get(i).unwrap());
        }
        page
    }

    fn next_refund_id(env: &Env) -> u32 {
        let mut counter: u32 = env
            .storage()
            .instance()
            .get(&DataKey::RefundCounter)
            .unwrap_or(0);
        let id = counter;
        counter += 1;
        env.storage()
            .instance()
            .set(&DataKey::RefundCounter, &counter);
        id
    }

    fn get_or_init_version(env: &Env) -> u32 {
        if let Some(version) = env
            .storage()
            .instance()
            .get::<DataKey, u32>(&DataKey::ContractVersion)
        {
            version
        } else {
            let initial_version = 1u32;
            env.storage()
                .instance()
                .set(&DataKey::ContractVersion, &initial_version);
            initial_version
        }
    }

    // --- Helper Functions for Stats and Whitelist ---

    /// Check if `caller` is a registered delegate for `merchant` (#167).
    /// #1174: Panic if `delegate` has a cap below `amount`.
    fn enforce_delegate_cap(env: &Env, merchant: &Address, delegate: &Address, amount: i128) {
        let cap: Option<i128> = env
            .storage()
            .persistent()
            .get(&DataKey3::DelegateApproveCap(merchant.clone(), delegate.clone()));
        if let Some(cap) = cap {
            if amount > cap {
                panic!("Refund amount exceeds delegate approval cap");
            }
        }
    }

    /// #1283: Approvals by `delegate` for `merchant` still inside the rolling window.
    /// An approval at time `t` counts until `t + DELEGATE_DAILY_WINDOW_SECONDS`.
    fn delegate_daily_approvals_in_window(
        env: &Env,
        merchant: &Address,
        delegate: &Address,
    ) -> Vec<(u64, i128)> {
        let now = env.ledger().timestamp();
        let approvals: Vec<(u64, i128)> = env
            .storage()
            .persistent()
            .get(&DataKey3::DelegateDailyApprovals(
                merchant.clone(),
                delegate.clone(),
            ))
            .unwrap_or(Vec::new(env));
        let mut kept = Vec::new(env);
        for (at, amount) in approvals.iter() {
            if at.saturating_add(DELEGATE_DAILY_WINDOW_SECONDS) > now {
                kept.push_back((at, amount));
            }
        }
        kept
    }

    /// #1283: Total `delegate` has approved for `merchant` in the rolling window.
    fn delegate_daily_spent(env: &Env, merchant: &Address, delegate: &Address) -> i128 {
        let mut spent: i128 = 0;
        for (_, amount) in Self::delegate_daily_approvals_in_window(env, merchant, delegate).iter()
        {
            spent = spent.saturating_add(amount);
        }
        spent
    }

    /// #1283: Panic with `RefundError::DelegateDailyCapExceeded` if approving `amount`
    /// would take `delegate` past its rolling daily cap; otherwise record the approval.
    /// Approvals are recorded even when the delegate has no cap, so a cap set later
    /// still counts approvals made earlier in the window.
    fn consume_delegate_daily_allowance(
        env: &Env,
        merchant: &Address,
        delegate: &Address,
        amount: i128,
    ) {
        let mut approvals = Self::delegate_daily_approvals_in_window(env, merchant, delegate);
        let cap: Option<i128> = env
            .storage()
            .persistent()
            .get(&DataKey3::DelegateDailyCap(merchant.clone(), delegate.clone()));
        if let Some(cap) = cap {
            let spent = Self::delegate_daily_spent(env, merchant, delegate);
            if spent.saturating_add(amount) > cap {
                panic_with_error!(env, RefundError::DelegateDailyCapExceeded);
            }
        }

        approvals.push_back((env.ledger().timestamp(), amount));
        let key = DataKey3::DelegateDailyApprovals(merchant.clone(), delegate.clone());
        env.storage().persistent().set(&key, &approvals);
        env.storage().persistent().extend_ttl(
            &key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
    }

    fn save_refund(env: &Env, refund: &Refund) {
        let key = DataKey::Refund(refund.id);
        env.storage().persistent().set(&key, refund);
        env.storage()
            .persistent()
            .extend_ttl(&key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
    }

    fn save_installment_plan(env: &Env, plan: &InstallmentPlan) {
        let key = DataKey3::InstallmentPlan(plan.refund_id);
        env.storage().persistent().set(&key, plan);
        env.storage()
            .persistent()
            .extend_ttl(&key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
    }

    fn is_merchant_delegate(env: &Env, merchant: &Address, caller: &Address) -> bool {
        let delegates: Vec<Address> = env
            .storage()
            .persistent()
            .get(&DataKey::MerchantDelegates(merchant.clone()))
            .unwrap_or(Vec::new(env));
        for addr in delegates.iter() {
            if addr == *caller {
                return true;
            }
        }
        false
    }

    fn is_merchant_auto_approved(env: &Env, merchant: &Address) -> bool {
        let whitelist: Vec<Address> = env
            .storage()
            .persistent()
            .get(&DataKey::AutoApprovedMerchants)
            .unwrap_or(Vec::new(env));

        for addr in whitelist.iter() {
            if addr == *merchant {
                return true;
            }
        }
        false
    }

    fn update_stats_on_request(env: &Env, merchant: &Address, _amount: i128) {
        // Update global stats
        let mut global_stats = Self::get_global_refund_stats(env);
        global_stats.total_requested += 1;
        env.storage()
            .instance()
            .set(&DataKey::GlobalRefundStats, &global_stats);

        // Update merchant stats
        let mut merchant_stats = Self::get_merchant_refund_stats(env, merchant.clone());
        merchant_stats.total_requested += 1;
        env.storage().persistent().set(
            &DataKey::MerchantRefundStats(merchant.clone()),
            &merchant_stats,
        );
        env.storage().persistent().extend_ttl(
            &DataKey::MerchantRefundStats(merchant.clone()),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
    }

    fn update_stats_on_approve(env: &Env, merchant: &Address) {
        // Update global stats
        let mut global_stats = Self::get_global_refund_stats(env);
        global_stats.total_approved += 1;
        env.storage()
            .instance()
            .set(&DataKey::GlobalRefundStats, &global_stats);

        // Update merchant stats
        let mut merchant_stats = Self::get_merchant_refund_stats(env, merchant.clone());
        merchant_stats.total_approved += 1;
        env.storage().persistent().set(
            &DataKey::MerchantRefundStats(merchant.clone()),
            &merchant_stats,
        );
        env.storage().persistent().extend_ttl(
            &DataKey::MerchantRefundStats(merchant.clone()),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
    }

    fn update_stats_on_reject(env: &Env, merchant: &Address) {
        // Update global stats
        let mut global_stats = Self::get_global_refund_stats(env);
        global_stats.total_rejected += 1;
        env.storage()
            .instance()
            .set(&DataKey::GlobalRefundStats, &global_stats);

        // Update merchant stats
        let mut merchant_stats = Self::get_merchant_refund_stats(env, merchant.clone());
        merchant_stats.total_rejected += 1;
        env.storage().persistent().set(
            &DataKey::MerchantRefundStats(merchant.clone()),
            &merchant_stats,
        );
        env.storage().persistent().extend_ttl(
            &DataKey::MerchantRefundStats(merchant.clone()),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
    }

    fn append_to_pending_queue(env: &Env, refund_id: u32) {
        let mut queue: Vec<u32> = env
            .storage()
            .persistent()
            .get(&DataKey::PendingRefundQueue)
            .unwrap_or(Vec::new(env));
        queue.push_back(refund_id);
        env.storage()
            .persistent()
            .set(&DataKey::PendingRefundQueue, &queue);
        env.storage().persistent().extend_ttl(
            &DataKey::PendingRefundQueue,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
    }

    fn remove_from_pending_queue(env: &Env, refund_id: u32) {
        let queue: Vec<u32> = env
            .storage()
            .persistent()
            .get(&DataKey::PendingRefundQueue)
            .unwrap_or(Vec::new(env));
        let mut new_queue = Vec::new(env);
        for id in queue.iter() {
            if id != refund_id {
                new_queue.push_back(id);
            }
        }
        env.storage()
            .persistent()
            .set(&DataKey::PendingRefundQueue, &new_queue);
        env.storage().persistent().extend_ttl(
            &DataKey::PendingRefundQueue,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
    }

    fn update_stats_on_process(env: &Env, merchant: &Address, amount: i128) {
        // Update global stats
        let mut global_stats = Self::get_global_refund_stats(env);
        global_stats.total_processed += 1;
        global_stats.total_amount_refunded += amount;
        env.storage()
            .instance()
            .set(&DataKey::GlobalRefundStats, &global_stats);

        // Update merchant stats
        let mut merchant_stats = Self::get_merchant_refund_stats(env, merchant.clone());
        merchant_stats.total_processed += 1;
        merchant_stats.total_amount_refunded += amount;
        env.storage().persistent().set(
            &DataKey::MerchantRefundStats(merchant.clone()),
            &merchant_stats,
        );
        env.storage().persistent().extend_ttl(
            &DataKey::MerchantRefundStats(merchant.clone()),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
    }

    // --- #583: Merchant Refund SLA Tracking Helpers ---

    fn get_or_init_merchant_sla(env: &Env, merchant: &Address) -> MerchantRefundSLA {
        env.storage()
            .persistent()
            .get(&DataKey2::MerchantRefundSLA(merchant.clone()))
            .unwrap_or(MerchantRefundSLA {
                total_response_ledgers: 0,
                responded_count: 0,
                max_response_ledgers: 0,
                missed_count: 0,
                auto_approved_count: 0,
            })
    }

    fn save_merchant_sla(env: &Env, merchant: &Address, sla: &MerchantRefundSLA) {
        env.storage()
            .persistent()
            .set(&DataKey2::MerchantRefundSLA(merchant.clone()), sla);
        env.storage().persistent().extend_ttl(
            &DataKey2::MerchantRefundSLA(merchant.clone()),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
    }

    /// Record a merchant response (approve/reject/counter-offer) for SLA.
    fn record_sla_response(env: &Env, merchant: &Address, requested_ledger: u32) {
        let current_ledger = env.ledger().sequence();
        let response_ledgers = current_ledger.saturating_sub(requested_ledger);
        let mut sla = Self::get_or_init_merchant_sla(env, merchant);
        sla.total_response_ledgers = sla
            .total_response_ledgers
            .saturating_add(response_ledgers as u64);
        sla.responded_count = sla.responded_count.saturating_add(1);
        if response_ledgers > sla.max_response_ledgers {
            sla.max_response_ledgers = response_ledgers;
        }
        Self::save_merchant_sla(env, merchant, &sla);
    }

    /// Record an auto-approved refund for SLA. If `missed` is true, the merchant
    /// missed a deadline before being auto-approved.
    fn record_sla_auto_approved(env: &Env, merchant: &Address, missed: bool) {
        let mut sla = Self::get_or_init_merchant_sla(env, merchant);
        sla.auto_approved_count = sla.auto_approved_count.saturating_add(1);
        if missed {
            sla.missed_count = sla.missed_count.saturating_add(1);
        }
        Self::save_merchant_sla(env, merchant, &sla);
    }

    /// Record a missed deadline for SLA (e.g. auto-reject after idle window).
    fn record_sla_missed(env: &Env, merchant: &Address) {
        let mut sla = Self::get_or_init_merchant_sla(env, merchant);
        sla.missed_count = sla.missed_count.saturating_add(1);
        Self::save_merchant_sla(env, merchant, &sla);
    }

    fn validate_refund_tiers(tiers: &Vec<(u64, u32)>) {
        let mut prev_max = 0u64;
        for i in 0..tiers.len() {
            let (max_seconds_since_payment, refund_bps) = tiers.get(i).unwrap();
            if i > 0 && max_seconds_since_payment < prev_max {
                panic!("Refund tiers must be sorted by max_seconds_since_payment");
            }
            if refund_bps > 10_000 {
                panic!("Refund tier bps must be <= 10000");
            }
            prev_max = max_seconds_since_payment;
        }
    }

    fn process_refund_internal(env: &Env, refund_id: u32) {
        let mut refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");

        if refund.status != RefundStatus::Approved {
            panic!("Refund is not approved");
        }

        let fee_bps: u32 = env
            .storage()
            .instance()
            .get(&DataKey::RefundFeeBps)
            .unwrap_or(0);

        // Restocking fee (if any) was already released to the merchant on approval.
        let refundable_amount = refund.amount - refund.restocking_fee;

        let fee_amount = if fee_bps > 0 {
            (refundable_amount as u128 * fee_bps as u128 / 10_000) as i128
        } else {
            0
        };

        let customer_amount = refundable_amount - fee_amount;

        let client = token::Client::new(env, &refund.token);
        let mut payout = RefundPayout {
            token: refund.token.clone(),
            amount: customer_amount,
            swapped: false,
        };
        if customer_amount > 0 {
            let recipient = Self::refund_recipient(&refund);

            // #1170: Pay in the customer's preferred token when possible,
            // otherwise fall back to the original token.
            let preferred: Option<Address> = env
                .storage()
                .persistent()
                .get(&DataKey3::RefundPreferredToken(refund_id));
            if let Some(preferred) = preferred {
                match Self::swap_refund_payout(
                    env,
                    &refund.token,
                    &preferred,
                    customer_amount,
                    &recipient,
                ) {
                    Ok(amount_out) => {
                        events::emit_refund_paid_in_preferred_token(
                            env,
                            refund_id,
                            refund.token.clone(),
                            preferred.clone(),
                            customer_amount,
                            amount_out,
                        );
                        payout = RefundPayout {
                            token: preferred,
                            amount: amount_out,
                            swapped: true,
                        };
                    }
                    Err(reason) => {
                        events::emit_refund_swap_failed(
                            env,
                            refund_id,
                            refund.token.clone(),
                            preferred,
                            customer_amount,
                            reason,
                        );
                    }
                }
            }

            if !payout.swapped {
                client.transfer(&env.current_contract_address(), &recipient, &customer_amount);
            }
        }
        env.storage()
            .persistent()
            .set(&DataKey3::RefundPayout(refund_id), &payout);
        env.storage().persistent().extend_ttl(
            &DataKey3::RefundPayout(refund_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        if fee_amount > 0 {
            if let Some(fee_recipient) = Self::processing_fee_destination(env) {
                client.transfer(&env.current_contract_address(), &fee_recipient, &fee_amount);
                events::emit_refund_fee_collected(env, refund_id, fee_amount);
            }
        }

        let already_refunded: i128 = env
            .storage()
            .persistent()
            .get(&DataKey::RefundedAmount(refund.payment_id))
            .unwrap_or(0);
        let new_total = already_refunded + refund.amount;
        env.storage()
            .persistent()
            .set(&DataKey::RefundedAmount(refund.payment_id), &new_total);
        env.storage().persistent().extend_ttl(
            &DataKey::RefundedAmount(refund.payment_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        // #349: Also update the dedicated PaymentRefundedAmount key and emit partial refund event
        let prev_processed: i128 = env
            .storage()
            .persistent()
            .get(&DataKey::PaymentRefundedAmount(refund.payment_id))
            .unwrap_or(0);
        let new_processed_total = prev_processed + refund.amount;
        env.storage()
            .persistent()
            .set(&DataKey::PaymentRefundedAmount(refund.payment_id), &new_processed_total);
        env.storage().persistent().extend_ttl(
            &DataKey::PaymentRefundedAmount(refund.payment_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        let payment_contract_addr: Address = env
            .storage()
            .instance()
            .get(&DataKey::PaymentContractAddress)
            .expect("Payment contract not configured");
        let payment_client =
            payment_contract::PaymentContractClient::new(env, &payment_contract_addr);

        let remaining_amount = if let Ok(Ok(payment)) = payment_client.try_get_payment(&refund.payment_id) {
            let remaining_refundable = payment.amount - new_total;
            if remaining_refundable <= payment.amount / 10 {
                events::emit_partial_refund_cap_applied(env, refund_id, remaining_refundable);
            }
            remaining_refundable
        } else {
            0
        };

        // #349: Emit PartialRefundProcessed with cumulative tracking
        events::emit_partial_refund_processed(env, refund.payment_id, refund.amount, remaining_amount);

        refund.status = RefundStatus::Processed;
        refund.processed_at = Some(env.ledger().timestamp());
        refund.fee_amount = if fee_amount > 0 {
            Some(fee_amount)
        } else {
            None
        };

        env.storage()
            .persistent()
            .set(&DataKey::Refund(refund_id), &refund);
        env.storage().persistent().extend_ttl(
            &DataKey::Refund(refund_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        Self::update_stats_on_process(env, &refund.merchant, refund.amount);

        events::emit_refund_processed(
            env,
            refund_id,
            refund.customer,
            customer_amount,
            refund.processed_at.unwrap(),
        );
    }

    // --- Counter-Offer Negotiation ---

    /// Admin configures the default resolution when a counter-offer expires.
    /// `accept` = true means the original refund amount is paid out; false means the refund is rejected.
    pub fn set_counter_offer_resolution(env: Env, admin: Address, accept: bool) {
        Self::require_not_paused(&env);
        admin.require_auth();
        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Not initialized");
        if admin != stored_admin {
            panic!("Only admin can configure counter-offer default resolution");
        }
        env.storage()
            .instance()
            .set(&DataKey::CounterOfferDefaultResolution, &accept);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Settle an expired counter-offer. Callable by anyone after the expiry timestamp.
    /// Default behaviour: accept the original refund amount (configurable by admin).
    pub fn settle_expired_counter_offer(env: Env, refund_id: u32) {
        Self::require_not_paused(&env);

        let mut refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");

        if refund.status != RefundStatus::CounterOffered {
            panic!("Refund is not in CounterOffered state");
        }

        let offer: CounterOffer = env
            .storage()
            .persistent()
            .get(&DataKey::CounterOffer(refund_id))
            .expect("Counter-offer not found");

        let now = env.ledger().timestamp();
        if now <= offer.expiry {
            panic!("Counter-offer has not expired yet");
        }

        let accept_on_expiry: bool = env
            .storage()
            .instance()
            .get(&DataKey::CounterOfferDefaultResolution)
            .unwrap_or(DEFAULT_COUNTER_OFFER_ACCEPT_ON_EXPIRY);

        let original_amount = refund.amount;
        let client = token::Client::new(&env, &refund.token);

        if accept_on_expiry {
            // Pay out the original refund amount to the customer
            client.transfer(
                &env.current_contract_address(),
                &Self::refund_recipient(&refund),
                &original_amount,
            );
            refund.status = RefundStatus::Processed;
            refund.processed_at = Some(now);
            Self::update_stats_on_process(&env, &refund.merchant, original_amount);
        } else {
            // Return escrowed funds to customer and reject
            client.transfer(
                &env.current_contract_address(),
                &Self::refund_recipient(&refund),
                &original_amount,
            );
            refund.status = RefundStatus::Rejected;
            refund.rejected_at = Some(now);
            Self::update_stats_on_reject(&env, &refund.merchant);
        }

        env.storage()
            .persistent()
            .remove(&DataKey::CounterOffer(refund_id));

        env.storage()
            .persistent()
            .set(&DataKey::Refund(refund_id), &refund);
        env.storage().persistent().extend_ttl(
            &DataKey::Refund(refund_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        Self::remove_from_pending_queue(&env, refund_id);

        events::emit_counter_offer_expired(&env, refund_id, accept_on_expiry, original_amount);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Admin sets the counter-offer expiry window in seconds.
    pub fn set_counter_offer_expiry_seconds(env: Env, admin: Address, seconds: u64) {
        Self::require_not_paused(&env);
        admin.require_auth();
        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Not initialized");
        if admin != stored_admin {
            panic!("Only admin can configure counter-offer expiry");
        }
        if seconds == 0 {
            panic!("Expiry must be positive");
        }
        env.storage()
            .instance()
            .set(&DataKey::CounterOfferExpirySeconds, &seconds);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Returns the configured counter-offer expiry in seconds.
    /// Default: 172_800 (48 hours) if never set.
    pub fn get_counter_offer_expiry_seconds(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&DataKey::CounterOfferExpirySeconds)
            .unwrap_or(DEFAULT_COUNTER_OFFER_EXPIRY_SECONDS)
    }

    /// Merchant submits a counter-offer (partial amount) for a refund request.
    ///
    /// The first offer requires `Requested` status. Subsequent offers while the
    /// refund is still `CounterOffered` replace the live offer and append to
    /// the negotiation history so multi-round bargaining is queryable.
    pub fn counter_offer_refund(env: Env, merchant: Address, refund_id: u32, amount: i128) {
        Self::require_not_paused(&env);
        merchant.require_auth();

        if amount <= 0 {
            panic!("Counter-offer amount must be positive");
        }

        let mut refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");

        if refund.status != RefundStatus::Requested
            && refund.status != RefundStatus::CounterOffered
        {
            panic!("Refund is not open for counter-offer");
        }

        if merchant != refund.merchant {
            panic!("Only the merchant can make a counter-offer");
        }

        if amount > refund.amount {
            panic!("Counter-offer cannot exceed original refund amount");
        }

        let expiry_seconds: u64 = env
            .storage()
            .instance()
            .get(&DataKey::CounterOfferExpirySeconds)
            .unwrap_or(DEFAULT_COUNTER_OFFER_EXPIRY_SECONDS);

        let now = env.ledger().timestamp();
        let offer = CounterOffer {
            amount,
            offered_at: now,
            expiry: now + expiry_seconds,
        };

        env.storage()
            .persistent()
            .set(&DataKey::CounterOffer(refund_id), &offer);
        env.storage().persistent().extend_ttl(
            &DataKey::CounterOffer(refund_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        // Append to negotiation history (preserved after accept/reject).
        let history_key = DataKey2::CounterOfferHistory(refund_id);
        let mut history: Vec<CounterOffer> = env
            .storage()
            .persistent()
            .get(&history_key)
            .unwrap_or(Vec::new(&env));
        history.push_back(offer.clone());
        env.storage().persistent().set(&history_key, &history);
        env.storage().persistent().extend_ttl(
            &history_key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        let was_requested = refund.status == RefundStatus::Requested;
        refund.status = RefundStatus::CounterOffered;
        env.storage()
            .persistent()
            .set(&DataKey::Refund(refund_id), &refund);
        env.storage().persistent().extend_ttl(
            &DataKey::Refund(refund_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        // #583: Record merchant response time for first counter-offer (non-auto-approved only).
        if was_requested && refund.auto_approved_source.is_none() {
            Self::record_sla_response(&env, &refund.merchant, refund.requested_ledger);
        }

        events::emit_refund_counter_offered(&env, refund_id, merchant, amount, offer.expiry);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Customer accepts the counter-offer; the counter-offer amount is released immediately.
    pub fn accept_counter_offer(env: Env, customer: Address, refund_id: u32) {
        Self::require_not_paused(&env);
        customer.require_auth();

        let mut refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");

        if refund.status != RefundStatus::CounterOffered {
            panic!("Refund is not in CounterOffered state");
        }

        if customer != refund.customer {
            panic!("Only the customer can accept a counter-offer");
        }

        let offer: CounterOffer = env
            .storage()
            .persistent()
            .get(&DataKey::CounterOffer(refund_id))
            .expect("Counter-offer not found");

        let now = env.ledger().timestamp();
        if now > offer.expiry {
            // Expired — auto-escalate to admin
            Self::escalate_counter_offer_to_admin(&env, refund_id, &mut refund);
            return;
        }

        // Transfer counter-offer amount to customer
        let client = token::Client::new(&env, &refund.token);
        client.transfer(
            &env.current_contract_address(),
            &Self::refund_recipient(&refund),
            &offer.amount,
        );

        refund.status = RefundStatus::Processed;
        refund.processed_at = Some(now);
        refund.fee_amount = None;

        env.storage()
            .persistent()
            .set(&DataKey::Refund(refund_id), &refund);
        env.storage().persistent().extend_ttl(
            &DataKey::Refund(refund_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        env.storage()
            .persistent()
            .remove(&DataKey::CounterOffer(refund_id));

        events::emit_refund_counter_accepted(&env, refund_id, customer, offer.amount);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Customer rejects the counter-offer; escalates to admin review.
    pub fn reject_counter_offer(env: Env, customer: Address, refund_id: u32) {
        Self::require_not_paused(&env);
        customer.require_auth();

        let mut refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");

        if refund.status != RefundStatus::CounterOffered {
            panic!("Refund is not in CounterOffered state");
        }

        if customer != refund.customer {
            panic!("Only the customer can reject a counter-offer");
        }

        env.storage()
            .persistent()
            .remove(&DataKey::CounterOffer(refund_id));

        Self::escalate_counter_offer_to_admin(&env, refund_id, &mut refund);

        events::emit_refund_counter_rejected(&env, refund_id, customer);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Check if a counter-offer has expired and auto-escalate if so.
    /// Anyone can call this to trigger expiry escalation.
    pub fn check_counter_offer_expiry(env: Env, refund_id: u32) {
        Self::require_not_paused(&env);

        let mut refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");

        if refund.status != RefundStatus::CounterOffered {
            panic!("Refund is not in CounterOffered state");
        }

        let offer: CounterOffer = env
            .storage()
            .persistent()
            .get(&DataKey::CounterOffer(refund_id))
            .expect("Counter-offer not found");

        if env.ledger().timestamp() <= offer.expiry {
            panic!("Counter-offer has not expired yet");
        }

        env.storage()
            .persistent()
            .remove(&DataKey::CounterOffer(refund_id));
        Self::escalate_counter_offer_to_admin(&env, refund_id, &mut refund);
    }

    fn escalate_counter_offer_to_admin(env: &Env, refund_id: u32, refund: &mut Refund) {
        refund.status = RefundStatus::UnderAppeal;
        env.storage()
            .persistent()
            .set(&DataKey::Refund(refund_id), refund);
        env.storage().persistent().extend_ttl(
            &DataKey::Refund(refund_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
    }

    /// Returns every counter-offer round for `refund_id` in submission order.
    /// Refunds with no negotiation return an empty vec.
    pub fn get_counter_offer_history(env: Env, refund_id: u32) -> Vec<CounterOffer> {
        env.storage()
            .persistent()
            .get(&DataKey2::CounterOfferHistory(refund_id))
            .unwrap_or(Vec::new(&env))
    }

    // --- Issue #238: Refund Priority Labelling ---

    /// Admin overrides the priority of any pending refund request.
    pub fn set_refund_priority(env: Env, admin: Address, refund_id: u32, priority: Priority) {
        Self::require_not_paused(&env);
        Self::require_admin(&env, &admin);
        let mut refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");
        if refund.status != RefundStatus::Requested {
            panic!("Can only set priority on Requested refunds");
        }
        refund.priority = priority;
        env.storage()
            .persistent()
            .set(&DataKey::Refund(refund_id), &refund);
        env.storage().persistent().extend_ttl(
            &DataKey::Refund(refund_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        events::emit_refund_priority_set(&env, refund_id, priority as u32, admin);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    // ─── #217: Batch Refund Processing ───────────────────────────────────────

    /// Admin sets the maximum batch size for batch refund operations.
    pub fn set_max_batch_size(env: Env, admin: Address, max_batch_size: u32) {
        Self::require_not_paused(&env);
        admin.require_auth();
        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Not initialized");
        if admin != stored_admin {
            panic!("Only admin can set max batch size");
        }
        if max_batch_size == 0 {
            panic!("Max batch size must be positive");
        }
        env.storage()
            .instance()
            .set(&DataKey::MaxBatchSize, &max_batch_size);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Returns pending refunds sorted: High first, then Medium, then Low; within same priority oldest first.
    /// Returns (page_items, total_pending, has_more).
    pub fn get_admin_refund_queue(env: Env, page: u32, page_size: u32) -> (Vec<Refund>, u32, bool) {
        let effective_size = page_size.min(50);
        let queue: Vec<u32> = env
            .storage()
            .persistent()
            .get(&DataKey::PendingRefundQueue)
            .unwrap_or(Vec::new(&env));

        // Collect (priority_ord, requested_at, refund_id) for sorting
        // priority_ord: High=0, Medium=1, Low=2
        let mut entries: Vec<(u32, u64, u32)> = Vec::new(&env);
        for i in 0..queue.len() {
            let rid = queue.get(i).unwrap();
            if let Some(r) = env
                .storage()
                .persistent()
                .get::<DataKey, Refund>(&DataKey::Refund(rid))
            {
                if r.status == RefundStatus::Requested {
                    let pord = r.priority as u32;
                    entries.push_back((pord, r.requested_at, rid));
                }
            }
        }

        // Insertion sort by (priority_ord ASC, requested_at ASC)
        let n = entries.len();
        for i in 1..n {
            let mut j = i;
            while j > 0 {
                let a = entries.get(j - 1).unwrap();
                let b = entries.get(j).unwrap();
                if a.0 > b.0 || (a.0 == b.0 && a.1 > b.1) {
                    entries.set(j - 1, b);
                    entries.set(j, a);
                    j -= 1;
                } else {
                    break;
                }
            }
        }

        let total = entries.len();
        let start = (page * effective_size).min(total);
        let end = (start + effective_size).min(total);
        let mut result: Vec<Refund> = Vec::new(&env);
        for i in start..end {
            let (_, _, rid) = entries.get(i).unwrap();
            if let Some(r) = env
                .storage()
                .persistent()
                .get::<DataKey, Refund>(&DataKey::Refund(rid))
            {
                result.push_back(r);
            }
        }
        let has_more = end < total;
        (result, total, has_more)
    }

    /// Approve multiple pending refund requests in a single transaction.
    /// Skips IDs that are not in Requested status rather than reverting.
    /// Returns a BatchRefundResult with processed and skipped IDs.
    pub fn batch_approve_refunds(
        env: Env,
        admin: Address,
        refund_ids: Vec<u32>,
    ) -> BatchRefundResult {
        Self::require_not_paused(&env);
        admin.require_auth();

        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Not initialized");
        if admin != stored_admin {
            panic!("Only admin can batch approve refunds");
        }

        let max_batch: u32 = env
            .storage()
            .instance()
            .get(&DataKey::MaxBatchSize)
            .unwrap_or(DEFAULT_MAX_BATCH_SIZE);

        if refund_ids.len() > max_batch {
            panic!("Batch size exceeds maximum allowed");
        }

        let mut processed = Vec::new(&env);
        let mut skipped = Vec::new(&env);
        let now = env.ledger().timestamp();

        for i in 0..refund_ids.len() {
            let refund_id = refund_ids.get(i).unwrap();
            let maybe_refund: Option<Refund> =
                env.storage().persistent().get(&DataKey::Refund(refund_id));

            match maybe_refund {
                // #1277: refunds missing required evidence are skipped, not approved.
                Some(mut refund)
                    if refund.status == RefundStatus::Requested
                        && Self::required_evidence_met(&env, &refund) =>
                {
                    refund.status = RefundStatus::Approved;
                    refund.approved_at = Some(now);
                    Self::apply_restocking_fee(&env, &mut refund);
                    env.storage()
                        .persistent()
                        .set(&DataKey::Refund(refund_id), &refund);
                    env.storage().persistent().extend_ttl(
                        &DataKey::Refund(refund_id),
                        PERSISTENT_LIFETIME_THRESHOLD,
                        PERSISTENT_BUMP_AMOUNT,
                    );
                    // #583: Record merchant response time for SLA (non-auto-approved only).
                    if refund.auto_approved_source.is_none() {
                        Self::record_sla_response(&env, &refund.merchant, refund.requested_ledger);
                    }
                    Self::remove_from_pending_queue(&env, refund_id);
                    Self::decrement_fraud_score(&env, &refund.customer);
                    Self::update_stats_on_approve(&env, &refund.merchant);
                    events::emit_refund_approved(
                        &env,
                        refund_id,
                        admin.clone(),
                        now,
                        refund.restocking_fee,
                    );
                    processed.push_back(refund_id);
                }
                _ => {
                    skipped.push_back(refund_id);
                }
            }
        }

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);

        BatchRefundResult { processed, skipped }
    }

    /// Reject multiple pending refund requests in a single transaction.
    /// Skips IDs that are not in Requested status rather than reverting.
    /// Returns a BatchRefundResult with processed and skipped IDs.
    pub fn batch_reject_refunds(
        env: Env,
        admin: Address,
        refund_ids: Vec<u32>,
        reason_hash: BytesN<32>,
    ) -> BatchRefundResult {
        Self::require_not_paused(&env);
        admin.require_auth();

        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Not initialized");
        if admin != stored_admin {
            panic!("Only admin can batch reject refunds");
        }

        let max_batch: u32 = env
            .storage()
            .instance()
            .get(&DataKey::MaxBatchSize)
            .unwrap_or(DEFAULT_MAX_BATCH_SIZE);

        if refund_ids.len() > max_batch {
            panic!("Batch size exceeds maximum allowed");
        }

        let mut processed = Vec::new(&env);
        let mut skipped = Vec::new(&env);
        let now = env.ledger().timestamp();

        for i in 0..refund_ids.len() {
            let refund_id = refund_ids.get(i).unwrap();
            let maybe_refund: Option<Refund> =
                env.storage().persistent().get(&DataKey::Refund(refund_id));

            match maybe_refund {
                Some(mut refund) if refund.status == RefundStatus::Requested => {
                    refund.status = RefundStatus::Rejected;
                    refund.rejected_at = Some(now);
                    env.storage()
                        .persistent()
                        .set(&DataKey::Refund(refund_id), &refund);
                    env.storage().persistent().extend_ttl(
                        &DataKey::Refund(refund_id),
                        PERSISTENT_LIFETIME_THRESHOLD,
                        PERSISTENT_BUMP_AMOUNT,
                    );
                    Self::remove_from_pending_queue(&env, refund_id);
                    Self::increment_fraud_score(
                        &env,
                        &refund.customer,
                        Symbol::new(&env, "admin_rejected"),
                    );
                    Self::update_stats_on_reject(&env, &refund.merchant);
                    events::emit_refund_rejected(
                        &env,
                        refund_id,
                        admin.clone(),
                        String::from_str(&env, "batch_reject"),
                        now,
                    );
                    processed.push_back(refund_id);
                }
                _ => {
                    skipped.push_back(refund_id);
                }
            }
        }

        // Store reason_hash for audit (emit as event)
        env.events().publish(
            (Symbol::new(&env, "BatchRejectReason"),),
            (admin.clone(), reason_hash),
        );

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);

        BatchRefundResult { processed, skipped }
    }

    // ─── #274: Merchant Reserve Fund ─────────────────────────────────────────

    /// Admin sets the global reserve ratio in basis points (e.g. 200 = 2%).
    pub fn set_reserve_ratio_bps(env: Env, admin: Address, ratio_bps: u32) {
        Self::require_not_paused(&env);
        Self::require_admin(&env, &admin);
        if ratio_bps > 10_000 {
            panic!("reserve_ratio_bps cannot exceed 10000");
        }
        env.storage()
            .instance()
            .set(&DataKey::ReserveRatioBps, &ratio_bps);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Merchant deposits reserve funds held by the contract.
    pub fn deposit_reserve(env: Env, merchant: Address, token: Address, amount: i128) {
        Self::require_not_paused(&env);
        merchant.require_auth();
        if amount <= 0 {
            panic!("amount must be positive");
        }
        Self::require_token_allowed(&env, &token);
        let client = token::Client::new(&env, &token);
        client.transfer(&merchant, &env.current_contract_address(), &amount);
        let key = DataKey::MerchantReserve(merchant.clone());
        let current: i128 = env.storage().persistent().get(&key).unwrap_or(0);
        let new_balance = current + amount;
        env.storage().persistent().set(&key, &new_balance);
        env.storage().persistent().extend_ttl(
            &key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        // Clear flagged status if now compliant
        let flag_key = DataKey::MerchantFlagged(merchant.clone());
        if env.storage().persistent().has(&flag_key) {
            let required = Self::required_reserve_internal(&env, &merchant);
            if new_balance >= required {
                env.storage().persistent().remove(&flag_key);
            }
        }
        events::emit_reserve_deposited(&env, merchant, amount);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Merchant withdraws excess reserve (must maintain minimum).
    pub fn withdraw_reserve(env: Env, merchant: Address, token: Address, amount: i128) {
        Self::require_not_paused(&env);
        merchant.require_auth();
        if amount <= 0 {
            panic!("amount must be positive");
        }
        let key = DataKey::MerchantReserve(merchant.clone());
        let current: i128 = env.storage().persistent().get(&key).unwrap_or(0);
        let required = Self::required_reserve_internal(&env, &merchant);
        if current - amount < required {
            panic!("WithdrawalWouldBreachMinimum: reserve would fall below required minimum");
        }
        let new_balance = current - amount;
        env.storage().persistent().set(&key, &new_balance);
        env.storage().persistent().extend_ttl(
            &key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        let client = token::Client::new(&env, &token);
        client.transfer(&env.current_contract_address(), &merchant, &amount);
        events::emit_reserve_withdrawn(&env, merchant, amount);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Check if a merchant is compliant with the reserve requirement.
    /// Flags non-compliant merchants; compliant merchants are unflagged.
    pub fn check_reserve_compliance(env: Env, admin: Address, merchant: Address) -> bool {
        Self::require_admin(&env, &admin);
        let current: i128 = env
            .storage()
            .persistent()
            .get(&DataKey::MerchantReserve(merchant.clone()))
            .unwrap_or(0);
        let required = Self::required_reserve_internal(&env, &merchant);
        let compliant = current >= required;
        let flag_key = DataKey::MerchantFlagged(merchant.clone());
        if !compliant {
            env.storage().persistent().set(&flag_key, &true);
            env.storage().persistent().extend_ttl(
                &flag_key,
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );
            events::emit_merchant_flagged_low_reserve(&env, merchant, current, required);
        } else if env.storage().persistent().has(&flag_key) {
            env.storage().persistent().remove(&flag_key);
        }
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        compliant
    }

    /// Get the current reserve balance for a merchant.
    pub fn get_merchant_reserve(env: Env, merchant: Address) -> i128 {
        env.storage()
            .persistent()
            .get(&DataKey::MerchantReserve(merchant))
            .unwrap_or(0)
    }

    /// Whether a merchant is flagged for reserve non-compliance.
    /// Returns `false` if the merchant has never been flagged.
    pub fn is_merchant_flagged(env: Env, merchant: Address) -> bool {
        env.storage()
            .persistent()
            .get(&DataKey::MerchantFlagged(merchant))
            .unwrap_or(false)
    }

    /// Get the recorded payment volume for a merchant.
    /// Returns `0` if the merchant has no recorded volume.
    pub fn get_merchant_volume(env: Env, merchant: Address) -> i128 {
        env.storage()
            .persistent()
            .get(&DataKey::MerchantVolume(merchant))
            .unwrap_or(0)
    }

    /// Record payment volume for a merchant (called when a payment is created).
    /// Adds `amount` to the merchant's tracked volume used for reserve compliance.
    /// `caller` must authorize and match the configured payment contract address.
    pub fn record_payment_volume(env: Env, caller: Address, merchant: Address, amount: i128) {
        Self::require_not_paused(&env);
        caller.require_auth();
        let payment_contract_addr: Address = env
            .storage()
            .instance()
            .get(&DataKey::PaymentContractAddress)
            .expect("Payment contract not configured");
        if caller != payment_contract_addr {
            panic!("Unauthorized: caller is not the configured payment contract");
        }
        if amount <= 0 {
            return;
        }
        let key = DataKey::MerchantVolume(merchant.clone());
        let current: i128 = env.storage().persistent().get(&key).unwrap_or(0);
        env.storage().persistent().set(&key, &(current + amount));
        env.storage().persistent().extend_ttl(
            &key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        // Block new payment if merchant is flagged
        if env
            .storage()
            .persistent()
            .has(&DataKey::MerchantFlagged(merchant))
        {
            panic!("ReserveBelowMinimum: merchant is non-compliant; deposit reserve before creating payments");
        }
    }

    fn required_reserve_internal(env: &Env, merchant: &Address) -> i128 {
        let ratio_bps: u32 = env
            .storage()
            .instance()
            .get(&DataKey::ReserveRatioBps)
            .unwrap_or(0);
        if ratio_bps == 0 {
            return 0;
        }
        let volume: i128 = env
            .storage()
            .persistent()
            .get(&DataKey::MerchantVolume(merchant.clone()))
            .unwrap_or(0);
        (volume * ratio_bps as i128) / 10_000
    }

    // ─── #276: Merchant Counter-Dispute Evidence Window ───────────────────────

    /// Admin sets the merchant response window in ledgers.
    pub fn set_merchant_response_window(env: Env, admin: Address, window_ledgers: u32) {
        Self::require_not_paused(&env);
        Self::require_admin(&env, &admin);
        if window_ledgers == 0 {
            panic!("window_ledgers must be positive");
        }
        env.storage()
            .instance()
            .set(&DataKey::MerchantResponseWindow, &window_ledgers);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Get the merchant response window in ledgers.
    /// Returns 0 if not configured.
    pub fn get_merchant_response_window(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::MerchantResponseWindow)
            .unwrap_or(0)
    }

    /// Merchant submits evidence hashes before the deadline.
    /// `content_hash` is a SHA-256 hash of the actual evidence content anchored on-chain (#365).
    /// While the window is open, a second call from the same merchant overwrites the previous hash.
    /// After the window closes, any submission is rejected.
    pub fn submit_refund_evidence(
        env: Env,
        merchant: Address,
        refund_id: u32,
        evidence_hashes: Vec<BytesN<32>>,
        statement_hash: BytesN<32>,
        content_hash: BytesN<32>,
    ) {
        Self::require_not_paused(&env);
        merchant.require_auth();
        let mut refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");
        if refund.merchant != merchant {
            panic!("Only the refund merchant can submit evidence");
        }
        if refund.status != RefundStatus::Requested && refund.status != RefundStatus::EvidenceSubmitted {
            panic!("Evidence can only be submitted for Requested or EvidenceSubmitted refunds");
        }
        // Window check: reject if deadline has passed
        if refund.merch_response_deadline > 0
            && env.ledger().sequence() > refund.merch_response_deadline
        {
            // Deadline passed — auto-advance status if not already advanced
            if refund.status != RefundStatus::EvidencePeriodExpired {
                refund.status = RefundStatus::EvidencePeriodExpired;
                env.storage()
                    .persistent()
                    .set(&DataKey::Refund(refund_id), &refund);
                env.storage().persistent().extend_ttl(
                    &DataKey::Refund(refund_id),
                    PERSISTENT_LIFETIME_THRESHOLD,
                    PERSISTENT_BUMP_AMOUNT,
                );
                events::emit_evidence_period_expired(&env, refund_id, merchant);
            }
            panic!("EvidenceDeadlinePassed");
        }
        let num_hashes = evidence_hashes.len();
        let evidence = RefundEvidence {
            evidence_hashes,
            statement_hash: statement_hash.clone(),
            submitted_at_ledger: env.ledger().sequence(),
        };
        env.storage()
            .persistent()
            .set(&DataKey::RefundEvidence(refund_id), &evidence);
        env.storage().persistent().extend_ttl(
            &DataKey::RefundEvidence(refund_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        // #365: Anchor content hash on-chain; overwrites any prior hash while window is open
        env.storage()
            .persistent()
            .set(&DataKey2::EvidenceHash(refund_id, merchant.clone()), &content_hash);
        env.storage().persistent().extend_ttl(
            &DataKey2::EvidenceHash(refund_id, merchant.clone()),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        refund.evidence_submitted = true;
        refund.status = RefundStatus::EvidenceSubmitted;
        env.storage()
            .persistent()
            .set(&DataKey::Refund(refund_id), &refund);
        env.storage().persistent().extend_ttl(
            &DataKey::Refund(refund_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        let now = env.ledger().timestamp();
        events::emit_evidence_anchored(&env, refund_id, merchant.clone(), content_hash, now);
        events::emit_merchant_evidence_submitted(
            &env,
            refund_id,
            merchant,
            num_hashes,
            statement_hash,
        );
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Get the evidence record for a refund.
    pub fn get_refund_evidence(env: Env, refund_id: u32) -> Option<RefundEvidence> {
        env.storage()
            .persistent()
            .get(&DataKey::RefundEvidence(refund_id))
    }

    // ─── #365: Evidence Hash Anchoring ───────────────────────────────────────

    /// Returns `true` if the stored content hash for `(refund_id, submitter)` matches `hash`.
    /// Returns `false` if no hash is stored or the stored value differs.
    /// This view never mutates storage.
    pub fn verify_evidence(env: Env, refund_id: u32, submitter: Address, hash: BytesN<32>) -> bool {
        let stored: Option<BytesN<32>> = env
            .storage()
            .persistent()
            .get(&DataKey2::EvidenceHash(refund_id, submitter));
        match stored {
            Some(h) => h == hash,
            None => false,
        }
    }

    // ─────────────────────────────────────────────────────────────────────────
    // Feature: Refund Escalating Mediation Timeline
    // ─────────────────────────────────────────────────────────────────────────

    /// Admin configures the primary review deadline window in ledgers.
    pub fn set_primary_review_window(env: Env, admin: Address, ledgers: u32) {
        Self::require_not_paused(&env);
        Self::require_admin(&env, &admin);
        if ledgers == 0 {
            panic!("ledgers must be positive");
        }
        env.storage()
            .instance()
            .set(&DataKey2::PrimaryReviewDeadlineLedgers, &ledgers);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Admin configures the senior review deadline window in ledgers.
    pub fn set_senior_review_window(env: Env, admin: Address, ledgers: u32) {
        Self::require_not_paused(&env);
        Self::require_admin(&env, &admin);
        if ledgers == 0 {
            panic!("ledgers must be positive");
        }
        env.storage()
            .instance()
            .set(&DataKey2::SeniorReviewDeadlineLedgers, &ledgers);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Get the configured senior review deadline window in ledgers
    /// (default: `DEFAULT_SENIOR_REVIEW_DEADLINE_LEDGERS` = 34_560, ~48 hours).
    pub fn get_senior_review_window(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey2::SeniorReviewDeadlineLedgers)
            .unwrap_or(DEFAULT_SENIOR_REVIEW_DEADLINE_LEDGERS)
    }

    /// Admin registers the senior arbiter address.
    pub fn set_senior_arbiter(env: Env, admin: Address, arbiter: Address) {
        Self::require_not_paused(&env);
        Self::require_admin(&env, &admin);
        env.storage()
            .instance()
            .set(&DataKey2::SeniorArbiter, &arbiter);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Admin enables or disables auto-approval when the senior arbiter misses their deadline.
    pub fn set_auto_approve_on_senior_miss(env: Env, admin: Address, flag: bool) {
        Self::require_not_paused(&env);
        Self::require_admin(&env, &admin);
        env.storage()
            .instance()
            .set(&DataKey2::AutoApproveOnSeniorMiss, &flag);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Returns whether refunds are auto-approved when the senior arbiter misses their deadline.
    /// Default: false if never set.
    pub fn get_auto_approve_on_senior_miss(env: Env) -> bool {
        env.storage()
            .instance()
            .get(&DataKey2::AutoApproveOnSeniorMiss)
            .unwrap_or(false)
    }

    /// Get the configured senior arbiter address.
    pub fn get_senior_arbiter(env: Env) -> Option<Address> {
        env.storage().instance().get(&DataKey2::SeniorArbiter)
    }

    /// Escalate a refund to the senior arbiter after the primary review deadline has passed.
    /// Callable by any party. Panics if primary deadline has not yet passed.
    pub fn escalate_to_senior(env: Env, caller: Address, refund_id: u32) {
        Self::require_not_paused(&env);
        caller.require_auth();

        let mut refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");

        if refund.status != RefundStatus::Requested
            && refund.status != RefundStatus::EvidenceSubmitted
            && refund.status != RefundStatus::EvidencePeriodExpired
        {
            panic!("EscalationNotAllowed: refund is not in an escalatable state");
        }

        if refund.primary_review_deadline_ledger == 0 {
            panic!("EscalationNotAllowed: no primary review deadline configured for this refund");
        }

        if env.ledger().sequence() < refund.primary_review_deadline_ledger {
            panic!("PrimaryDeadlineNotPassed: primary review deadline has not elapsed");
        }

        let senior_arbiter: Address = env
            .storage()
            .instance()
            .get(&DataKey2::SeniorArbiter)
            .expect("SeniorArbiterNotConfigured");

        let senior_window: u32 = env
            .storage()
            .instance()
            .get(&DataKey2::SeniorReviewDeadlineLedgers)
            .unwrap_or(DEFAULT_SENIOR_REVIEW_DEADLINE_LEDGERS);

        refund.status = RefundStatus::EscalatedToSenior;
        refund.senior_review_deadline_ledger = env.ledger().sequence() + senior_window;

        env.storage()
            .persistent()
            .set(&DataKey::Refund(refund_id), &refund);
        env.storage().persistent().extend_ttl(
            &DataKey::Refund(refund_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_refund_escalated(&env, refund_id, caller, senior_arbiter);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Senior arbiter resolves an escalated refund dispute.
    /// If approved: processes refund (transfers tokens to customer).
    /// If not approved: returns escrowed tokens to customer and marks rejected.
    pub fn resolve_escalated_refund(
        env: Env,
        senior_arbiter: Address,
        refund_id: u32,
        approved: bool,
        resolution_hash: BytesN<32>,
    ) {
        Self::require_not_paused(&env);
        senior_arbiter.require_auth();

        let stored_arbiter: Address = env
            .storage()
            .instance()
            .get(&DataKey2::SeniorArbiter)
            .expect("SeniorArbiterNotConfigured");

        if senior_arbiter != stored_arbiter {
            panic!("UnauthorizedSeniorArbiter");
        }

        let mut refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");

        if refund.status != RefundStatus::EscalatedToSenior {
            panic!("RefundNotEscalated");
        }

        let now = env.ledger().timestamp();
        let client = token::Client::new(&env, &refund.token);

        if approved {
            let fee_bps: u32 = env
                .storage()
                .instance()
                .get(&DataKey::RefundFeeBps)
                .unwrap_or(0);
            let fee_amount = if fee_bps > 0 {
                (refund.amount as u128 * fee_bps as u128 / 10_000) as i128
            } else {
                0
            };
            let customer_amount = refund.amount - fee_amount;
            if customer_amount > 0 {
                client.transfer(
                    &env.current_contract_address(),
                    &Self::refund_recipient(&refund),
                    &customer_amount,
                );
            }
            if fee_amount > 0 {
                if let Some(fee_recipient) = Self::processing_fee_destination(&env) {
                    client.transfer(&env.current_contract_address(), &fee_recipient, &fee_amount);
                    events::emit_refund_fee_collected(&env, refund_id, fee_amount);
                }
            }
            let already_refunded: i128 = env
                .storage()
                .persistent()
                .get(&DataKey::RefundedAmount(refund.payment_id))
                .unwrap_or(0);
            env.storage().persistent().set(
                &DataKey::RefundedAmount(refund.payment_id),
                &(already_refunded + refund.amount),
            );
            env.storage().persistent().extend_ttl(
                &DataKey::RefundedAmount(refund.payment_id),
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );
            refund.status = RefundStatus::Processed;
            refund.approved_at = Some(now);
            refund.processed_at = Some(now);
            refund.fee_amount = if fee_amount > 0 {
                Some(fee_amount)
            } else {
                None
            };
            Self::update_stats_on_approve(&env, &refund.merchant);
            Self::update_stats_on_process(&env, &refund.merchant, refund.amount);
        } else {
            client.transfer(
                &env.current_contract_address(),
                &Self::refund_recipient(&refund),
                &refund.amount,
            );
            refund.status = RefundStatus::Rejected;
            refund.rejected_at = Some(now);
            Self::update_stats_on_reject(&env, &refund.merchant);
        }

        env.storage()
            .persistent()
            .set(&DataKey::Refund(refund_id), &refund);
        env.storage().persistent().extend_ttl(
            &DataKey::Refund(refund_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        Self::remove_from_pending_queue(&env, refund_id);

        events::emit_escalated_refund_resolved(
            &env,
            refund_id,
            senior_arbiter,
            approved,
            resolution_hash,
        );

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Trigger auto-approval when the senior arbiter has missed their deadline.
    /// Callable by anyone after the senior deadline passes.
    /// Only executes if `auto_approve_on_senior_miss` is true.
    pub fn trigger_senior_auto_approve(env: Env, refund_id: u32) {
        Self::require_not_paused(&env);

        let auto_approve: bool = env
            .storage()
            .instance()
            .get(&DataKey2::AutoApproveOnSeniorMiss)
            .unwrap_or(false);

        if !auto_approve {
            panic!("AutoApproveOnSeniorMissDisabled");
        }

        let mut refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");

        if refund.status != RefundStatus::EscalatedToSenior {
            panic!("RefundNotEscalated");
        }

        if refund.senior_review_deadline_ledger == 0
            || env.ledger().sequence() < refund.senior_review_deadline_ledger
        {
            panic!("SeniorDeadlineNotPassed");
        }

        let now = env.ledger().timestamp();
        let fee_bps: u32 = env
            .storage()
            .instance()
            .get(&DataKey::RefundFeeBps)
            .unwrap_or(0);
        let fee_amount = if fee_bps > 0 {
            (refund.amount as u128 * fee_bps as u128 / 10_000) as i128
        } else {
            0
        };
        let customer_amount = refund.amount - fee_amount;
        let client = token::Client::new(&env, &refund.token);
        if customer_amount > 0 {
            client.transfer(
                &env.current_contract_address(),
                &Self::refund_recipient(&refund),
                &customer_amount,
            );
        }
        if fee_amount > 0 {
            if let Some(fee_recipient) = Self::processing_fee_destination(&env) {
                client.transfer(&env.current_contract_address(), &fee_recipient, &fee_amount);
                events::emit_refund_fee_collected(&env, refund_id, fee_amount);
            }
        }
        let already_refunded: i128 = env
            .storage()
            .persistent()
            .get(&DataKey::RefundedAmount(refund.payment_id))
            .unwrap_or(0);
        env.storage().persistent().set(
            &DataKey::RefundedAmount(refund.payment_id),
            &(already_refunded + refund.amount),
        );
        env.storage().persistent().extend_ttl(
            &DataKey::RefundedAmount(refund.payment_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        refund.status = RefundStatus::Processed;
        refund.processed_at = Some(now);
        refund.auto_approved_source = Some(String::from_str(&env, "senior_miss"));
        refund.fee_amount = if fee_amount > 0 {
            Some(fee_amount)
        } else {
            None
        };

        env.storage()
            .persistent()
            .set(&DataKey::Refund(refund_id), &refund);
        env.storage().persistent().extend_ttl(
            &DataKey::Refund(refund_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        Self::remove_from_pending_queue(&env, refund_id);
        Self::update_stats_on_process(&env, &refund.merchant, refund.amount);

        events::emit_refund_auto_approved_senior_miss(&env, refund_id);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// #586: Admin view of refunds currently awaiting senior review.
    /// Only refunds with status `EscalatedToSenior` are returned (resolved
    /// escalations move to `Processed`/`Rejected` and drop out of this view).
    /// `limit` is capped at 50 per call.
    pub fn list_pending_senior_escalations(env: Env, offset: u32, limit: u32) -> Vec<u32> {
        let effective_limit = limit.min(50);
        let counter: u32 = env
            .storage()
            .instance()
            .get(&DataKey::RefundCounter)
            .unwrap_or(0);

        let mut result = Vec::new(&env);
        let mut matched: u32 = 0;
        for refund_id in 0..counter {
            let refund: Refund = match env.storage().persistent().get(&DataKey::Refund(refund_id)) {
                Some(r) => r,
                None => continue,
            };
            if refund.status != RefundStatus::EscalatedToSenior {
                continue;
            }
            if matched >= offset && result.len() < effective_limit {
                result.push_back(refund_id);
            }
            matched += 1;
        }
        result
    }

    // ─────────────────────────────────────────────────────────────────────────
    // Feature: Refund Customer Abuse Score
    // ─────────────────────────────────────────────────────────────────────────

    /// Admin sets the abuse score block threshold.
    pub fn set_abuse_block_threshold(env: Env, admin: Address, threshold: u32) {
        Self::require_admin(&env, &admin);
        if threshold == 0 {
            panic!("threshold must be positive");
        }
        env.storage()
            .instance()
            .set(&DataKey2::AbuseBlockThreshold, &threshold);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Admin sets how long (in ledgers) a customer stays blocked after hitting the threshold.
    pub fn set_block_duration_ledgers(env: Env, admin: Address, ledgers: u64) {
        Self::require_admin(&env, &admin);
        if ledgers == 0 {
            panic!("ledgers must be positive");
        }
        env.storage()
            .instance()
            .set(&DataKey2::BlockDurationLedgers, &ledgers);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Returns the configured customer abuse block duration in ledgers.
    /// Default: 518_400 (~30 days at 5 s/ledger) if never set.
    pub fn get_block_duration_ledgers(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&DataKey2::BlockDurationLedgers)
            .unwrap_or(DEFAULT_BLOCK_DURATION_LEDGERS)
    }

    /// Get the abuse block configuration: (threshold, block_duration_ledgers).
    /// Returns defaults if not configured.
    pub fn get_abuse_block_config(env: Env) -> (u32, u64) {
        let threshold: u32 = env
            .storage()
            .instance()
            .get(&DataKey2::AbuseBlockThreshold)
            .unwrap_or(100); // Default threshold
        let block_duration: u64 = env
            .storage()
            .instance()
            .get(&DataKey2::BlockDurationLedgers)
            .unwrap_or(DEFAULT_BLOCK_DURATION_LEDGERS);
        (threshold, block_duration)
    }

    /// Admin sets the rapid-submission detection window in ledgers.
    pub fn set_rapid_submission_window(env: Env, admin: Address, ledgers: u32) {
        Self::require_admin(&env, &admin);
        if ledgers == 0 {
            panic!("ledgers must be positive");
        }
        env.storage()
            .instance()
            .set(&DataKey2::RapidSubmissionWindowLedgers, &ledgers);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Admin flags a specific refund denial as abusive, applying the elevated +20 increment.
    pub fn flag_refund_abuse(env: Env, admin: Address, refund_id: u32) {
        Self::require_admin(&env, &admin);

        let refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");

        if refund.status != RefundStatus::Rejected {
            panic!("OnlyRejectedRefundsCanBeFlagged");
        }

        Self::increment_abuse_score(&env, &refund.customer, 10, true); // +10 more on top of existing +10

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Admin clears a customer's abuse record.
    pub fn reset_customer_abuse_score(env: Env, admin: Address, customer: Address) {
        Self::require_admin(&env, &admin);

        let zero_record = RefundAbuseRecord {
            total_requests: 0,
            denied_count: 0,
            auto_denied_count: 0,
            rapid_submission_count: 0,
            abuse_score: 0,
            blocked_until_ledger: 0,
            last_increment_ledger: 0,
            last_submission_ledger: 0,
        };
        env.storage().persistent().set(
            &DataKey2::CustomerAbuseRecord(customer.clone()),
            &zero_record,
        );
        env.storage().persistent().extend_ttl(
            &DataKey2::CustomerAbuseRecord(customer.clone()),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        reputation::report(&env, &customer, 0);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// #1191: Admin sets (or clears with `None`) the cross-contract
    /// reputation registry that customers' abuse score changes are reported
    /// to. This contract must be allowlisted as a source in the registry for
    /// reports to be recorded; a rejected report never blocks a refund flow.
    pub fn set_reputation_registry(env: Env, admin: Address, registry: Option<Address>) {
        Self::require_admin(&env, &admin);
        reputation::set_registry(&env, &registry);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    pub fn get_reputation_registry(env: Env) -> Option<Address> {
        reputation::registry(&env)
    }

    /// #1275: Admin sets (or clears with `None`) the minimum combined score
    /// from the reputation registry that a customer needs for rule-based
    /// auto-approval (threshold, reason-code rules, fast lane). Only applied
    /// when a registry is set. A customer with no score, or a registry call
    /// that fails, is judged by the existing rules.
    pub fn set_min_reputation_score(env: Env, admin: Address, min_score: Option<u32>) {
        Self::require_admin(&env, &admin);
        if let Some(score) = min_score {
            if score > reputation::MAX_MIN_COMBINED_SCORE {
                panic!("Minimum reputation score exceeds maximum");
            }
        }
        reputation::set_min_combined_score(&env, &min_score);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    pub fn get_min_reputation_score(env: Env) -> Option<u32> {
        reputation::min_combined_score(&env)
    }

    /// Public read: returns the customer's abuse record with lazy decay applied.
    pub fn get_customer_abuse_score(env: Env, customer: Address) -> RefundAbuseRecord {
        Self::load_abuse_record_with_decay(&env, &customer)
    }

    /// #580: Admin view of customers currently above the abuse block
    /// threshold (with lazy decay applied), correctly paginated.
    /// A customer reset via `reset_customer_abuse_score` drops out of this
    /// view since their decayed score falls back below the threshold.
    /// Returns an empty vec if no threshold is configured. `limit` is
    /// capped at 50 per call.
    pub fn list_abuse_flagged_customers(
        env: Env,
        offset: u32,
        limit: u32,
    ) -> Vec<(Address, RefundAbuseRecord)> {
        let effective_limit = limit.min(50);
        let threshold: u32 = env
            .storage()
            .instance()
            .get(&DataKey2::AbuseBlockThreshold)
            .unwrap_or(u32::MAX);

        let tracked: Vec<Address> = env
            .storage()
            .persistent()
            .get(&DataKey2::AbuseTrackedCustomers)
            .unwrap_or(Vec::new(&env));

        let mut result = Vec::new(&env);
        let mut matched: u32 = 0;
        for customer in tracked.iter() {
            let record = Self::load_abuse_record_with_decay(&env, &customer);
            if record.abuse_score < threshold {
                continue;
            }
            if matched >= offset && result.len() < effective_limit {
                result.push_back((customer, record));
            }
            matched += 1;
        }
        result
    }

    // ─── #355: Configurable Abuse Score Decay ────────────────────────────────

    /// Admin configures the exponential decay parameters for the abuse score system.
    ///
    /// - `period_ledgers`: number of ledgers between decay applications (e.g. 10_000).
    ///   After each period the score is multiplied by `factor_bps / 10_000`.
    /// - `factor_bps`: decay factor in basis points (e.g. 5000 = halve every period).
    ///   Must be < 10_000 (a factor ≥ 10_000 would mean no decay or score growth).
    ///   Use 0 to disable decay entirely.
    ///
    /// Updating these parameters does NOT reset existing scores; the new values are
    /// used the next time a score is mutated or read.
    pub fn set_abuse_score_decay_params(
        env: Env,
        admin: Address,
        period_ledgers: u64,
        factor_bps: u32,
    ) {
        Self::require_admin(&env, &admin);

        if factor_bps > 10_000 {
            panic!("factor_bps must be <= 10_000 (10_000 = no decay)");
        }
        if period_ledgers == 0 && factor_bps > 0 {
            panic!("period_ledgers must be positive when factor_bps > 0");
        }

        env.storage()
            .instance()
            .set(&DataKey2::AbuseScoreDecayPeriodLedgers, &period_ledgers);
        env.storage()
            .instance()
            .set(&DataKey2::AbuseScoreDecayFactorBps, &factor_bps);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Get the configured abuse score decay params as `(period_ledgers, factor_bps)`
    /// (default: `(10_000, 5_000)` — halve the score every 10_000 ledgers).
    pub fn get_abuse_score_decay_params(env: Env) -> (u64, u32) {
        (
            Self::get_abuse_decay_period_ledgers(env.clone()),
            Self::get_abuse_score_decay_factor_bps(env),
        )
    }

    /// Get the configured abuse score decay period in ledgers (default: 10_000).
    pub fn get_abuse_decay_period_ledgers(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&DataKey2::AbuseScoreDecayPeriodLedgers)
            .unwrap_or(10_000u64)
    }

    /// Get the configured abuse score decay factor in basis points (default: 5_000 = halve).
    pub fn get_abuse_score_decay_factor_bps(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey2::AbuseScoreDecayFactorBps)
            .unwrap_or(5_000u32)
    }

    /// Get the configured rapid-submission window in ledgers (default: 720).
    pub fn get_rapid_submission_window(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey2::RapidSubmissionWindowLedgers)
            .unwrap_or(DEFAULT_RAPID_SUBMISSION_WINDOW_LEDGERS)
    }

    // --- Internal abuse-score helpers ---

    fn load_abuse_record_with_decay(env: &Env, customer: &Address) -> RefundAbuseRecord {
        let mut record: RefundAbuseRecord = env
            .storage()
            .persistent()
            .get(&DataKey2::CustomerAbuseRecord(customer.clone()))
            .unwrap_or(RefundAbuseRecord {
                total_requests: 0,
                denied_count: 0,
                auto_denied_count: 0,
                rapid_submission_count: 0,
                abuse_score: 0,
                blocked_until_ledger: 0,
                last_increment_ledger: 0,
                last_submission_ledger: 0,
            });

        // #355: Configurable exponential decay.
        // effective_score = stored_score * (factor_bps / 10_000) ^ periods_elapsed
        // Computed on read; the decayed value is NOT written back (no storage mutation on read).
        if record.abuse_score > 0 {
            let current_ledger = env.ledger().sequence() as u64;
            if current_ledger > record.last_increment_ledger {
                let decay_period: u64 = env
                    .storage()
                    .instance()
                    .get(&DataKey2::AbuseScoreDecayPeriodLedgers)
                    .unwrap_or(10_000u64);
                let decay_factor_bps: u32 = env
                    .storage()
                    .instance()
                    .get(&DataKey2::AbuseScoreDecayFactorBps)
                    .unwrap_or(5_000u32); // default: halve every period

                if decay_period > 0 {
                    let elapsed = current_ledger - record.last_increment_ledger;
                    let periods = (elapsed / decay_period) as u32;
                    if periods > 0 {
                        // Apply (factor_bps / 10_000) ^ periods multiplicatively
                        let mut score = record.abuse_score as u128;
                        for _ in 0..periods {
                            score = score.saturating_mul(decay_factor_bps as u128) / 10_000;
                            if score == 0 {
                                break;
                            }
                        }
                        record.abuse_score = score as u32;
                    }
                }
            }
        }

        record
    }

    /// Write back the decay-adjusted record and emit `AbuseScoreDecayed` when the
    /// score was reduced by decay. This is called from mutating paths so that the
    /// event is only emitted on state changes, not on read-only queries.
    fn persist_abuse_record_with_decay_event(
        env: &Env,
        customer: &Address,
        old_record: &RefundAbuseRecord,
        new_record: &RefundAbuseRecord,
    ) {
        if old_record.abuse_score > new_record.abuse_score {
            let decay_period: u64 = env
                .storage()
                .instance()
                .get(&DataKey2::AbuseScoreDecayPeriodLedgers)
                .unwrap_or(10_000u64);
            let elapsed = if new_record.last_increment_ledger > old_record.last_increment_ledger {
                0u64
            } else {
                let current = env.ledger().sequence() as u64;
                current.saturating_sub(old_record.last_increment_ledger)
            };
            let periods = if decay_period > 0 { (elapsed / decay_period) as u32 } else { 0 };
            events::emit_abuse_score_decayed(
                env,
                customer.clone(),
                old_record.abuse_score,
                new_record.abuse_score,
                periods,
            );
        }
        env.storage()
            .persistent()
            .set(&DataKey2::CustomerAbuseRecord(customer.clone()), new_record);
        env.storage().persistent().extend_ttl(
            &DataKey2::CustomerAbuseRecord(customer.clone()),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
    }

    fn check_abuse_block(env: &Env, customer: &Address) {
        let record = Self::load_abuse_record_with_decay(env, customer);
        let current_ledger = env.ledger().sequence() as u64;

        // Check if currently in a block window
        if record.blocked_until_ledger > 0 && current_ledger <= record.blocked_until_ledger {
            events::emit_customer_blocked_for_abuse(
                env,
                customer.clone(),
                record.blocked_until_ledger,
            );
            panic!("CustomerBlockedForAbuse");
        }

        // Check if score now exceeds threshold (even after decay)
        let threshold: u32 = env
            .storage()
            .instance()
            .get(&DataKey2::AbuseBlockThreshold)
            .unwrap_or(u32::MAX);

        if threshold != u32::MAX && record.abuse_score >= threshold {
            let block_duration: u64 = env
                .storage()
                .instance()
                .get(&DataKey2::BlockDurationLedgers)
                .unwrap_or(DEFAULT_BLOCK_DURATION_LEDGERS);
            let blocked_until = current_ledger + block_duration;

            let mut updated = record.clone();
            updated.blocked_until_ledger = blocked_until;
            env.storage()
                .persistent()
                .set(&DataKey2::CustomerAbuseRecord(customer.clone()), &updated);
            env.storage().persistent().extend_ttl(
                &DataKey2::CustomerAbuseRecord(customer.clone()),
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );

            events::emit_customer_blocked_for_abuse(env, customer.clone(), blocked_until);
            panic!("CustomerBlockedForAbuse");
        }
    }

    /// Adds `customer` to the registry of customers ever tracked by the
    /// abuse-score system, used by `list_abuse_flagged_customers` (#580).
    /// No-op if already tracked.
    fn track_abuse_customer(env: &Env, customer: &Address) {
        let mut tracked: Vec<Address> = env
            .storage()
            .persistent()
            .get(&DataKey2::AbuseTrackedCustomers)
            .unwrap_or(Vec::new(env));
        if !tracked.contains(customer) {
            tracked.push_back(customer.clone());
            env.storage()
                .persistent()
                .set(&DataKey2::AbuseTrackedCustomers, &tracked);
            env.storage().persistent().extend_ttl(
                &DataKey2::AbuseTrackedCustomers,
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );
        }
    }

    fn update_abuse_on_request(env: &Env, customer: &Address, current_seq: u32, rapid_window: u32) {
        Self::track_abuse_customer(env, customer);
        let old_record = Self::load_abuse_record_with_decay(env, customer);
        let mut record = old_record.clone();
        record.total_requests += 1;

        // Rapid submission detection (total_requests > 1 means at least one prior submission exists)
        if record.total_requests > 1
            && current_seq.saturating_sub(record.last_submission_ledger) < rapid_window
        {
            record.rapid_submission_count += 1;
            record.abuse_score = record.abuse_score.saturating_add(5);
            record.last_increment_ledger = env.ledger().sequence() as u64;

            events::emit_customer_abuse_score_updated(env, customer.clone(), record.abuse_score, 5);
        }

        record.last_submission_ledger = current_seq;

        // Emit decay event if score was reduced by decay, then persist
        Self::persist_abuse_record_with_decay_event(env, customer, &old_record, &record);
        if record.abuse_score != old_record.abuse_score {
            reputation::report(env, customer, record.abuse_score);
        }
    }

    fn increment_abuse_score(env: &Env, customer: &Address, delta: u32, is_elevated: bool) {
        Self::track_abuse_customer(env, customer);
        // Load with in-memory decay applied (does NOT write to storage)
        let old_record = Self::load_abuse_record_with_decay(env, customer);
        let mut record = old_record.clone();

        let effective_delta = if is_elevated { delta + 10 } else { delta };
        record.denied_count += 1;
        if is_elevated {
            record.auto_denied_count += 1;
        }
        record.abuse_score = record.abuse_score.saturating_add(effective_delta);
        record.last_increment_ledger = env.ledger().sequence() as u64;

        events::emit_customer_abuse_score_updated(
            env,
            customer.clone(),
            record.abuse_score,
            effective_delta,
        );

        // Check threshold and apply block
        let threshold: u32 = env
            .storage()
            .instance()
            .get(&DataKey2::AbuseBlockThreshold)
            .unwrap_or(u32::MAX);

        if threshold != u32::MAX && record.abuse_score >= threshold {
            let block_duration: u64 = env
                .storage()
                .instance()
                .get(&DataKey2::BlockDurationLedgers)
                .unwrap_or(DEFAULT_BLOCK_DURATION_LEDGERS);
            let current_ledger = env.ledger().sequence() as u64;
            let blocked_until = current_ledger + block_duration;
            record.blocked_until_ledger = blocked_until;
            events::emit_customer_blocked_for_abuse(env, customer.clone(), blocked_until);
        }

        // Persist; decay event emitted if score dropped due to exponential decay on load
        Self::persist_abuse_record_with_decay_event(env, customer, &old_record, &record);
        reputation::report(env, customer, record.abuse_score);
    }

    // ─────────────────────────────────────────────────────────────────────────
    // Feature: Cross-Contract Refund Registration
    // ─────────────────────────────────────────────────────────────────────────

    /// Admin adds a contract to the cross-contract refund whitelist.
    pub fn add_refund_origin_contract(env: Env, admin: Address, contract: Address) {
        Self::require_admin(&env, &admin);

        let mut whitelist: Vec<Address> = env
            .storage()
            .persistent()
            .get(&DataKey2::CrossContractWhitelist)
            .unwrap_or(Vec::new(&env));

        for addr in whitelist.iter() {
            if addr == contract {
                panic!("ContractAlreadyWhitelisted");
            }
        }

        whitelist.push_back(contract.clone());
        env.storage()
            .persistent()
            .set(&DataKey2::CrossContractWhitelist, &whitelist);
        env.storage().persistent().extend_ttl(
            &DataKey2::CrossContractWhitelist,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Admin removes a contract from the cross-contract refund whitelist.
    pub fn remove_refund_origin_contract(env: Env, admin: Address, contract: Address) {
        Self::require_admin(&env, &admin);

        let whitelist: Vec<Address> = env
            .storage()
            .persistent()
            .get(&DataKey2::CrossContractWhitelist)
            .unwrap_or(Vec::new(&env));

        let mut new_list = Vec::new(&env);
        let mut found = false;
        for addr in whitelist.iter() {
            if addr == contract {
                found = true;
            } else {
                new_list.push_back(addr);
            }
        }

        if !found {
            panic!("ContractNotWhitelisted");
        }

        env.storage()
            .persistent()
            .set(&DataKey2::CrossContractWhitelist, &new_list);
        env.storage().persistent().extend_ttl(
            &DataKey2::CrossContractWhitelist,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Privileged: called by a whitelisted origin contract to register a cross-contract refund.
    /// No token transfer occurs — the origin contract handles fund movement.
    /// Returns the new refund ID.
    pub fn register_cross_contract_refund(
        env: Env,
        origin_contract: Address,
        origin_id: u32,
        customer: Address,
        merchant: Address,
        token: Address,
        amount: i128,
        reason_code: u32,
    ) -> u32 {
        Self::require_not_paused(&env);
        origin_contract.require_auth();

        if amount <= 0 {
            panic!("amount must be positive");
        }

        // Verify origin_contract is whitelisted
        let whitelist: Vec<Address> = env
            .storage()
            .persistent()
            .get(&DataKey2::CrossContractWhitelist)
            .unwrap_or(Vec::new(&env));
        let mut allowed = false;
        for addr in whitelist.iter() {
            if addr == origin_contract {
                allowed = true;
                break;
            }
        }
        if !allowed {
            panic!("UnauthorisedOriginContract");
        }

        let refund_id = Self::next_refund_id(&env);
        let now = env.ledger().timestamp();

        let refund = Refund {
            id: refund_id,
            payment_id: 0,
            customer: customer.clone(),
            merchant: merchant.clone(),
            amount,
            token: token.clone(),
            status: RefundStatus::CrossContractRefunded,
            reason: String::from_str(&env, "cross_contract"),
            reason_code,
            requested_at: now,
            requested_ledger: env.ledger().sequence(),
            approved_at: Some(now),
            processed_at: Some(now),
            rejected_at: None,
            auto_approved_source: Some(String::from_str(&env, "cross_contract")),
            escrow_id: Some(origin_id),
            fee_amount: None,
            priority: Priority::Medium,
            merch_response_deadline: 0,
            evidence_submitted: false,
            primary_review_deadline_ledger: 0,
            senior_review_deadline_ledger: 0,
            origin_contract: Some(origin_contract.clone()),
            auto_approval_deadline_ledger: 0,
            extension_requested: false,
            restocking_fee: 0,
            destination: None,
        };

        env.storage()
            .persistent()
            .set(&DataKey::Refund(refund_id), &refund);
        env.storage().persistent().extend_ttl(
            &DataKey::Refund(refund_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        Self::append_index(&env, &DataKey::CustomerRefunds(customer.clone()), refund_id);
        Self::append_index(&env, &DataKey::MerchantRefunds(merchant.clone()), refund_id);

        // Add to cross-contract queue for admin visibility
        let mut cc_queue: Vec<u32> = env
            .storage()
            .persistent()
            .get(&DataKey2::CrossContractRefundQueue)
            .unwrap_or(Vec::new(&env));
        cc_queue.push_back(refund_id);
        env.storage()
            .persistent()
            .set(&DataKey2::CrossContractRefundQueue, &cc_queue);
        env.storage().persistent().extend_ttl(
            &DataKey2::CrossContractRefundQueue,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        // Count in per-merchant metrics
        Self::update_stats_on_request(&env, &merchant, amount);
        Self::update_stats_on_process(&env, &merchant, amount);

        events::emit_cross_contract_refund_registered(
            &env,
            refund_id,
            origin_contract,
            origin_id,
            customer,
            amount,
        );

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);

        refund_id
    }

    /// Get a page of the whitelisted origin contracts.
    ///
    /// Returns at most `limit` entries starting at `offset`. An `offset` at or
    /// past the end of the list (or a `limit` of `0`) yields an empty vector,
    /// while a page that straddles the end returns only the remaining entries.
    pub fn get_cross_contract_whitelist(env: Env, offset: u32, limit: u32) -> Vec<Address> {
        let whitelist: Vec<Address> = env
            .storage()
            .persistent()
            .get(&DataKey2::CrossContractWhitelist)
            .unwrap_or(Vec::new(&env));

        let total = whitelist.len();
        if limit == 0 || offset >= total {
            return Vec::new(&env);
        }

        let end = offset.saturating_add(limit).min(total);
        let mut page: Vec<Address> = Vec::new(&env);
        for i in offset..end {
            if let Some(addr) = whitelist.get(i) {
                page.push_back(addr);
            }
        }
        page
    }

    /// Get paginated cross-contract refund records for the admin queue.
    /// Returns (items, total, has_more).
    pub fn get_cross_contract_refund_queue(
        env: Env,
        page: u32,
        page_size: u32,
    ) -> (Vec<Refund>, u32, bool) {
        let effective_size = page_size.min(50);
        let queue: Vec<u32> = env
            .storage()
            .persistent()
            .get(&DataKey2::CrossContractRefundQueue)
            .unwrap_or(Vec::new(&env));
        let total = queue.len();
        let start = (page * effective_size).min(total);
        let end = (start + effective_size).min(total);
        let mut result: Vec<Refund> = Vec::new(&env);
        for i in start..end {
            let rid = queue.get(i).unwrap();
            if let Some(r) = env
                .storage()
                .persistent()
                .get::<DataKey, Refund>(&DataKey::Refund(rid))
            {
                result.push_back(r);
            }
        }
        (result, total, end < total)
    }

    // --- #334: Merchant Reserve Minimum Balance Requirement ---

    /// Merchant deposits into reserve balance (cross-contract callable).
    pub fn deposit_merchant_reserve(env: Env, merchant: Address, amount: i128) {
        Self::require_not_paused(&env);
        merchant.require_auth();

        if amount <= 0 {
            panic!("Amount must be positive");
        }

        let token: Address = env
            .storage()
            .instance()
            .get(&DataKey2::ReserveToken)
            .unwrap_or_else(|| panic!("Reserve token not configured"));

        let client = token::Client::new(&env, &token);
        client.transfer_from(
            &env.current_contract_address(),
            &merchant,
            &env.current_contract_address(),
            &amount,
        );

        Self::credit_merchant_reserve_balance(&env, merchant, amount);
    }

    /// #1269: Credits `amount` of the reserve token to a merchant's reserve
    /// from a settlement. Only the configured payment contract may call this.
    /// The caller transfers the tokens to this contract right after a
    /// successful call, in the same transaction, so a failed credit rolls
    /// back with the settlement and nothing is left unaccounted for.
    pub fn credit_reserve_from_settlement(
        env: Env,
        payment_contract: Address,
        merchant: Address,
        token: Address,
        amount: i128,
    ) {
        Self::require_not_paused(&env);
        let configured: Address = env
            .storage()
            .instance()
            .get(&DataKey::PaymentContractAddress)
            .expect("Payment contract not configured");
        if payment_contract != configured {
            panic!("Only the payment contract may credit reserves");
        }
        payment_contract.require_auth();
        if amount <= 0 {
            panic!("Amount must be positive");
        }
        let reserve_token: Address = env
            .storage()
            .instance()
            .get(&DataKey2::ReserveToken)
            .unwrap_or_else(|| panic!("Reserve token not configured"));
        if token != reserve_token {
            panic!("Token does not match reserve token");
        }
        Self::credit_merchant_reserve_balance(&env, merchant, amount);
    }

    /// Adds `amount` to the canonical (#334) reserve balance of `merchant`.
    /// Token movement is the caller's responsibility.
    fn credit_merchant_reserve_balance(env: &Env, merchant: Address, amount: i128) {
        let mut balance: i128 = env
            .storage()
            .persistent()
            .get(&DataKey2::MerchantReserveBalance(merchant.clone()))
            .unwrap_or(0);
        balance += amount;

        env.storage()
            .persistent()
            .set(&DataKey2::MerchantReserveBalance(merchant.clone()), &balance);
        env.storage().persistent().extend_ttl(
            &DataKey2::MerchantReserveBalance(merchant.clone()),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_merchant_reserve_deposited(env, merchant, amount, balance);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Check merchant reserve meets minimum requirement (cross-contract callable).
    pub fn check_merchant_reserve(env: Env, merchant: Address) -> bool {
        let min_bps: u32 = env
            .storage()
            .instance()
            .get(&DataKey2::MinReserveBpsOfMonthlyVolume)
            .unwrap_or(500); // 5% default

        // Check if waived
        let waiver_expiry: u32 = env
            .storage()
            .instance()
            .get(&DataKey2::ReserveWaiverExpiryLedger(merchant.clone()))
            .unwrap_or(0);
        if waiver_expiry > env.ledger().sequence() {
            return true;
        }

        let reserve: i128 = env
            .storage()
            .persistent()
            .get(&DataKey2::MerchantReserveBalance(merchant.clone()))
            .unwrap_or(0);

        let volume: i128 = env
            .storage()
            .persistent()
            .get(&DataKey::MerchantVolume(merchant.clone()))
            .unwrap_or(0);

        let minimum_required = (volume as u128 * min_bps as u128 / 10_000) as i128;
        let met = reserve >= minimum_required;
        let alert_bps: u32 = env
            .storage()
            .instance()
            .get(&DataKey2::ReserveAlertThresholdBps)
            .unwrap_or(10_000);
        let alert_at = minimum_required * alert_bps as i128 / 10_000;

        // Emit alert if low
        if reserve < alert_at {
            events::emit_merchant_reserve_low(&env, merchant, reserve, minimum_required);
        }

        met
    }

    /// Withdraw from merchant reserve (blocked if below minimum).
    pub fn withdraw_merchant_reserve(env: Env, merchant: Address, amount: i128) {
        Self::require_not_paused(&env);
        merchant.require_auth();

        if amount <= 0 {
            panic!("Amount must be positive");
        }

        let mut balance: i128 = env
            .storage()
            .persistent()
            .get(&DataKey2::MerchantReserveBalance(merchant.clone()))
            .unwrap_or(0);

        if balance < amount {
            panic!("Insufficient reserve balance");
        }

        // Funds locked for pending appeals can't be withdrawn.
        if balance - Self::reserve_locked(&env, &merchant) < amount {
            panic!("ReserveFundsLockedForAppeal");
        }

        // Check that withdrawal doesn't breach minimum
        let min_bps: u32 = env
            .storage()
            .instance()
            .get(&DataKey2::MinReserveBpsOfMonthlyVolume)
            .unwrap_or(500);

        let volume: i128 = env
            .storage()
            .persistent()
            .get(&DataKey::MerchantVolume(merchant.clone()))
            .unwrap_or(0);

        let minimum_required = (volume as u128 * min_bps as u128 / 10_000) as i128;

        if balance - amount < minimum_required {
            panic!("Withdrawal would breach minimum reserve requirement");
        }

        balance -= amount;
        env.storage()
            .persistent()
            .set(&DataKey2::MerchantReserveBalance(merchant.clone()), &balance);

        let token: Address = env
            .storage()
            .instance()
            .get(&DataKey2::ReserveToken)
            .unwrap_or_else(|| panic!("Reserve token not configured"));

        let client = token::Client::new(&env, &token);
        client.transfer(&env.current_contract_address(), &merchant, &amount);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Admin waives reserve requirement for a merchant.
    pub fn waive_reserve_requirement(
        env: Env,
        admin: Address,
        merchant: Address,
        waiver_expiry_ledger: u32,
    ) {
        Self::require_not_paused(&env);
        Self::require_admin(&env, &admin);

        env.storage().instance().set(
            &DataKey2::ReserveWaiverExpiryLedger(merchant.clone()),
            &waiver_expiry_ledger,
        );
        events::emit_reserve_requirement_waived(&env, merchant, waiver_expiry_ledger);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Get the active reserve-waiver expiry ledger for a merchant.
    /// Returns `None` when the merchant has no waiver, or the waiver has expired.
    pub fn get_reserve_waiver_expiry(env: Env, merchant: Address) -> Option<u32> {
        let expiry: u32 = env
            .storage()
            .instance()
            .get(&DataKey2::ReserveWaiverExpiryLedger(merchant))
            .unwrap_or(0);
        if expiry > env.ledger().sequence() {
            Some(expiry)
        } else {
            None
        }
    }

    pub fn set_reserve_config(
        env: Env,
        admin: Address,
        token: Address,
        min_bps: u32,
        alert_bps: u32,
    ) {
        Self::require_not_paused(&env);
        Self::require_admin(&env, &admin);
        env.storage().instance().set(&DataKey2::ReserveToken, &token);
        env.storage()
            .instance()
            .set(&DataKey2::MinReserveBpsOfMonthlyVolume, &min_bps);
        env.storage()
            .instance()
            .set(&DataKey2::ReserveAlertThresholdBps, &alert_bps);
    }

    /// Get the current reserve configuration: (reserve_token, min_reserve_bps, alert_threshold_bps).
    /// Uses the same fallbacks as deposit_merchant_reserve/check_merchant_reserve.
    pub fn get_reserve_config(env: Env) -> (Option<Address>, u32, u32) {
        let token: Option<Address> = env.storage().instance().get(&DataKey2::ReserveToken);
        let min_bps: u32 = env
            .storage()
            .instance()
            .get(&DataKey2::MinReserveBpsOfMonthlyVolume)
            .unwrap_or(500);
        let alert_bps: u32 = env
            .storage()
            .instance()
            .get(&DataKey2::ReserveAlertThresholdBps)
            .unwrap_or(10_000);
        (token, min_bps, alert_bps)
    }

    /// Canonical reserve currently locked for pending appeals.
    pub fn get_locked_reserve(env: Env, merchant: Address) -> i128 {
        Self::reserve_locked(&env, &merchant)
    }

    /// Canonical reserve that is free to withdraw or draw on (balance minus
    /// the amount locked for pending appeals).
    pub fn get_available_reserve(env: Env, merchant: Address) -> i128 {
        let balance: i128 = env
            .storage()
            .persistent()
            .get(&DataKey2::MerchantReserveBalance(merchant.clone()))
            .unwrap_or(0);
        (balance - Self::reserve_locked(&env, &merchant)).max(0)
    }

    /// Reserve amount locked for a refund's pending appeal (0 if none).
    pub fn get_appeal_reserve_lock(env: Env, refund_id: u32) -> i128 {
        env.storage()
            .persistent()
            .get(&DataKey2::AppealLockedAmount(refund_id))
            .unwrap_or(0)
    }

    fn reserve_locked(env: &Env, merchant: &Address) -> i128 {
        env.storage()
            .persistent()
            .get(&DataKey2::MerchantReserveLocked(merchant.clone()))
            .unwrap_or(0)
    }

    /// Locks up to the disputed amount from the merchant's available canonical
    /// reserve. Nothing is locked when no reserve token is configured, when it
    /// differs from the refund's token, or when the reserve is empty; a smaller
    /// reserve is locked in full. Returns the amount locked.
    fn lock_reserve_for_appeal(env: &Env, refund: &Refund) -> i128 {
        let reserve_token: Address = match env.storage().instance().get(&DataKey2::ReserveToken) {
            Some(t) => t,
            None => return 0,
        };
        if reserve_token != refund.token {
            return 0;
        }

        let balance: i128 = env
            .storage()
            .persistent()
            .get(&DataKey2::MerchantReserveBalance(refund.merchant.clone()))
            .unwrap_or(0);
        let locked_total = Self::reserve_locked(env, &refund.merchant);
        let available = (balance - locked_total).max(0);
        let to_lock = if refund.amount < available {
            refund.amount
        } else {
            available
        };
        if to_lock <= 0 {
            return 0;
        }

        let lock_key = DataKey2::AppealLockedAmount(refund.id);
        env.storage().persistent().set(&lock_key, &to_lock);
        env.storage().persistent().extend_ttl(
            &lock_key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        let total_key = DataKey2::MerchantReserveLocked(refund.merchant.clone());
        env.storage()
            .persistent()
            .set(&total_key, &(locked_total + to_lock));
        env.storage().persistent().extend_ttl(
            &total_key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        to_lock
    }

    /// Resolves the reserve lock of a refund's appeal. With `pay_out` the
    /// locked amount leaves the reserve and goes to the refund recipient;
    /// otherwise it is simply unlocked. Returns the amount that was locked.
    fn settle_appeal_lock(env: &Env, refund: &Refund, pay_out: bool) -> i128 {
        let lock_key = DataKey2::AppealLockedAmount(refund.id);
        let locked: i128 = env.storage().persistent().get(&lock_key).unwrap_or(0);
        if locked <= 0 {
            return 0;
        }
        env.storage().persistent().remove(&lock_key);

        let total_key = DataKey2::MerchantReserveLocked(refund.merchant.clone());
        let locked_total = Self::reserve_locked(env, &refund.merchant);
        env.storage()
            .persistent()
            .set(&total_key, &(locked_total - locked).max(0));
        env.storage().persistent().extend_ttl(
            &total_key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        if pay_out {
            let balance_key = DataKey2::MerchantReserveBalance(refund.merchant.clone());
            let balance: i128 = env.storage().persistent().get(&balance_key).unwrap_or(0);
            env.storage()
                .persistent()
                .set(&balance_key, &(balance - locked));
            env.storage().persistent().extend_ttl(
                &balance_key,
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );
            token::Client::new(env, &refund.token).transfer(
                &env.current_contract_address(),
                &Self::refund_recipient(refund),
                &locked,
            );
        }
        locked
    }

    /// #585: Admin-triggered one-time migration of a merchant's legacy (#274)
    /// reserve balance into the canonical (#334) reserve balance. Moves the
    /// full legacy balance, zeroes the legacy entry, and returns the amount
    /// migrated (0 if the merchant had no legacy balance). Total merchant
    /// reserve balance is preserved exactly — no funds are created or lost,
    /// only relocated between the two storage keys the two subsystems track.
    pub fn migrate_merchant_reserve(env: Env, admin: Address, merchant: Address) -> i128 {
        Self::require_not_paused(&env);
        Self::require_admin(&env, &admin);

        let legacy_key = DataKey::MerchantReserve(merchant.clone());
        let legacy_balance: i128 = env.storage().persistent().get(&legacy_key).unwrap_or(0);
        if legacy_balance == 0 {
            return 0;
        }

        env.storage().persistent().set(&legacy_key, &0i128);

        let canonical_key = DataKey2::MerchantReserveBalance(merchant.clone());
        let canonical_balance: i128 = env.storage().persistent().get(&canonical_key).unwrap_or(0);
        let new_canonical_balance = canonical_balance + legacy_balance;
        env.storage()
            .persistent()
            .set(&canonical_key, &new_canonical_balance);
        env.storage().persistent().extend_ttl(
            &canonical_key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_merchant_reserve_migrated(
            &env,
            merchant,
            legacy_balance,
            new_canonical_balance,
        );
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);

        legacy_balance
    }

    /// #579: Combined reserve balance view across both parallel reserve
    /// subsystems — the legacy (#274) `*_reserve` balances and the
    /// canonical (#334) `*_merchant_reserve` balances. Reports both side by
    /// side so a merchant/admin has one place to check reserve status
    /// without querying each subsystem separately. See
    /// `migrate_merchant_reserve` (#585) to consolidate the two into one.
    /// A merchant with no activity in either subsystem gets zeroed values.
    pub fn get_reserve_balance_summary(env: Env, merchant: Address) -> ReserveSummary {
        let legacy_reserve_balance: i128 = env
            .storage()
            .persistent()
            .get(&DataKey::MerchantReserve(merchant.clone()))
            .unwrap_or(0);
        let merchant_reserve_balance: i128 = env
            .storage()
            .persistent()
            .get(&DataKey2::MerchantReserveBalance(merchant.clone()))
            .unwrap_or(0);
        let total_reserve_balance = legacy_reserve_balance + merchant_reserve_balance;

        ReserveSummary {
            merchant,
            legacy_reserve_balance,
            merchant_reserve_balance,
            total_reserve_balance,
        }
    }

    pub fn set_merchant_response_deadline(
        env: Env,
        admin: Address,
        deadline_ledgers: u32,
        extension_ledgers: u32,
    ) {
        Self::require_not_paused(&env);
        Self::require_admin(&env, &admin);
        env.storage()
            .instance()
            .set(&DataKey2::MerchantResponseDeadlineLedgers, &deadline_ledgers);
        env.storage()
            .instance()
            .set(&DataKey2::RefundExtensionLedgers, &extension_ledgers);
    }

    /// Get the merchant response deadline and refund extension in ledgers.
    /// Returns `(0, 0)` when neither value has been configured.
    pub fn get_merchant_response_deadline(env: Env) -> (u32, u32) {
        let deadline_ledgers: u32 = env
            .storage()
            .instance()
            .get(&DataKey2::MerchantResponseDeadlineLedgers)
            .unwrap_or(0);
        let extension_ledgers: u32 = env
            .storage()
            .instance()
            .get(&DataKey2::RefundExtensionLedgers)
            .unwrap_or(0);
        (deadline_ledgers, extension_ledgers)
    }

    pub fn set_merchant_auto_approve_exempt(
        env: Env,
        admin: Address,
        merchant: Address,
        exempt: bool,
    ) {
        Self::require_not_paused(&env);
        Self::require_admin(&env, &admin);
        env.storage()
            .persistent()
            .set(&DataKey2::MerchantAutoApproveExempt(merchant), &exempt);
    }

    /// Get whether a merchant is exempt from auto-approval on non-response.
    /// Returns false if not set.
    pub fn get_merchant_auto_approve_exempt(env: Env, merchant: Address) -> bool {
        env.storage()
            .persistent()
            .get(&DataKey2::MerchantAutoApproveExempt(merchant))
            .unwrap_or(false)
    }

    // --- #335: Refund Auto-Approval on Merchant Non-Response ---

    /// Trigger auto-approval after merchant deadline has passed.
    pub fn trigger_auto_approval(env: Env, refund_id: u32) {
        Self::require_not_paused(&env);

        let mut refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");

        if refund.status != RefundStatus::Requested {
            panic!("RefundNotInRequestedState");
        }
        if env
            .storage()
            .persistent()
            .get::<DataKey2, bool>(&DataKey2::MerchantAutoApproveExempt(refund.merchant.clone()))
            .unwrap_or(false)
        {
            panic!("MerchantAutoApprovalExempt");
        }
        // #1284: Auto-approval is not a multisig approval; large refunds stay pending.
        refund_multisig::require_below_threshold(&env, &refund.merchant, refund.amount);

        let now_ledger = env.ledger().sequence();
        if now_ledger < refund.auto_approval_deadline_ledger {
            panic!("MerchantDeadlineNotPassed");
        }

        Self::ensure_required_evidence(&env, &refund);

        refund.status = RefundStatus::Approved;
        refund.approved_at = Some(env.ledger().timestamp());
        env.storage()
            .persistent()
            .set(&DataKey::Refund(refund_id), &refund);
        Self::process_refund_internal(&env, refund_id);
        // #1171: Merchant missed the deadline; compensate the customer.
        Self::apply_sla_penalty(&env, &refund);
        events::emit_refund_auto_approved(&env, refund_id, refund.customer, refund.amount);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Customer requests extension on merchant response deadline (one-time only).
    pub fn request_review_extension(
        env: Env,
        merchant: Address,
        refund_id: u32,
        reason_hash: BytesN<32>,
    ) {
        Self::require_not_paused(&env);
        merchant.require_auth();

        let mut refund: Refund = env
            .storage()
            .persistent()
            .get(&DataKey::Refund(refund_id))
            .expect("Refund not found");

        if refund.merchant != merchant {
            panic!("OnlyMerchantCanRequestExtension");
        }

        if refund.extension_requested {
            panic!("ExtensionAlreadyUsed");
        }

        let extension_ledgers: u32 = env
            .storage()
            .instance()
            .get(&DataKey2::RefundExtensionLedgers)
            .unwrap_or(120_960); // ~7 days

        refund.auto_approval_deadline_ledger += extension_ledgers;
        refund.extension_requested = true;

        env.storage()
            .persistent()
            .set(&DataKey::Refund(refund_id), &refund);
        env.storage().persistent().extend_ttl(
            &DataKey::Refund(refund_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_review_extension_granted(
            &env,
            refund_id,
            refund.auto_approval_deadline_ledger,
        );
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    // --- #320: Merchant On-Chain Refund Policy Registry ---

    /// Merchant publishes their refund policy.
    pub fn publish_refund_policy(
        env: Env,
        merchant: Address,
        eligible_window_ledgers: u32,
        max_refund_bps: u32,
        excluded_tags: Vec<Symbol>,
    ) {
        Self::require_not_paused(&env);
        merchant.require_auth();

        if max_refund_bps > 10_000 {
            panic!("MaxRefundBpsCannotExceed100Percent");
        }

        let was_update = env
            .storage()
            .persistent()
            .has(&DataKey2::MerchantRefundPolicy(merchant.clone()));
        let policy = RefundPolicy {
            eligible_window_ledgers,
            max_refund_bps,
            excluded_tags,
        };

        env.storage()
            .persistent()
            .set(&DataKey2::MerchantRefundPolicy(merchant.clone()), &policy);
        env.storage().persistent().extend_ttl(
            &DataKey2::MerchantRefundPolicy(merchant.clone()),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        if was_update {
            events::emit_refund_policy_updated(&env, merchant);
        } else {
            events::emit_refund_policy_published(
                &env,
                merchant,
                eligible_window_ledgers,
                max_refund_bps,
            );
        }
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    pub fn set_global_refund_policy(
        env: Env,
        admin: Address,
        eligible_window_ledgers: u32,
        max_refund_bps: u32,
        excluded_tags: Vec<Symbol>,
    ) {
        Self::require_not_paused(&env);
        Self::require_admin(&env, &admin);
        if max_refund_bps > 10_000 {
            panic!("MaxRefundBpsCannotExceed100Percent");
        }
        env.storage().instance().set(
            &DataKey2::GlobalRefundPolicy,
            &RefundPolicy {
                eligible_window_ledgers,
                max_refund_bps,
                excluded_tags,
            },
        );
    }

    /// Get the admin-configured global refund policy as
    /// `(eligible_window_ledgers, max_refund_bps, excluded_tags)`.
    /// Default if never set: `(u32::MAX, 10_000, [])` — no window limit, full
    /// refunds allowed and no excluded tags (same fallback used for enforcement).
    pub fn get_global_refund_policy(env: Env) -> (u32, u32, Vec<Symbol>) {
        let policy: RefundPolicy = env
            .storage()
            .instance()
            .get(&DataKey2::GlobalRefundPolicy)
            .unwrap_or(RefundPolicy {
                eligible_window_ledgers: u32::MAX,
                max_refund_bps: 10_000,
                excluded_tags: Vec::new(&env),
            });
        (
            policy.eligible_window_ledgers,
            policy.max_refund_bps,
            policy.excluded_tags,
        )
    }

    /// Validate refund against merchant's published policy.
    pub fn validate_against_policy(
        env: Env,
        merchant: Address,
        payment_created_at: u64,
        refund_amount: i128,
        payment_amount: i128,
        payment_tags: Vec<Symbol>,
    ) -> bool {
        if let Some(policy) = env
            .storage()
            .persistent()
            .get::<DataKey2, RefundPolicy>(&DataKey2::MerchantRefundPolicy(merchant.clone()))
        {
            // Check window
            let elapsed_seconds = env.ledger().timestamp().saturating_sub(payment_created_at);
            let elapsed_ledgers = (elapsed_seconds / 5) as u32; // Approximate
            if elapsed_ledgers > policy.eligible_window_ledgers {
                return false;
            }

            // Check amount
            let max_refund =
                (payment_amount as u128 * policy.max_refund_bps as u128 / 10_000) as i128;
            if refund_amount > max_refund {
                return false;
            }

            // Check tags
            for tag in &payment_tags {
                if Self::is_tag_excluded(&policy.excluded_tags, tag) {
                    return false;
                }
            }

            return true;
        }

        // No policy = no restrictions (or apply global default)
        true
    }

    fn refund_policy_for(env: &Env, merchant: &Address) -> RefundPolicy {
        env.storage()
            .persistent()
            .get(&DataKey2::MerchantRefundPolicy(merchant.clone()))
            .or_else(|| env.storage().instance().get(&DataKey2::GlobalRefundPolicy))
            .unwrap_or(RefundPolicy {
                eligible_window_ledgers: u32::MAX,
                max_refund_bps: 10_000,
                excluded_tags: Vec::new(env),
            })
    }

    /// Returns the full currently active `RefundPolicy` for a merchant (#583):
    /// the merchant's own published policy if set, else the admin global default,
    /// else the hardcoded fallback — the same resolution used to enforce refunds.
    pub fn export_refund_policy(env: Env, merchant: Address) -> ExportedRefundPolicy {
        let policy = Self::refund_policy_for(&env, &merchant);
        let default_restocking_fee_bps: u32 = env
            .storage()
            .persistent()
            .get(&DataKey2::MerchantDefaultRestockingFee(merchant.clone()))
            .unwrap_or(0);
        let mut restocking_fee_by_reason: Map<u32, u32> = Map::new(&env);
        for reason_code in 0..=MAX_REASON_CODE {
            if let Some(fee_bps) = env
                .storage()
                .persistent()
                .get::<DataKey2, u32>(&DataKey2::MerchantReasonRestockingFee(
                    merchant.clone(),
                    reason_code,
                ))
            {
                restocking_fee_by_reason.set(reason_code, fee_bps);
            }
        }
        ExportedRefundPolicy {
            eligible_window_ledgers: policy.eligible_window_ledgers,
            max_refund_bps: policy.max_refund_bps,
            excluded_tags: policy.excluded_tags,
            default_restocking_fee_bps,
            restocking_fee_by_reason,
        }
    }

    // --- Feature: Merchant Restocking Fee ---

    /// Admin sets the maximum restocking fee any merchant may configure.
    pub fn set_max_restocking_fee_bps(env: Env, admin: Address, max_bps: u32) {
        Self::require_admin(&env, &admin);
        if max_bps > 10_000 {
            panic!("MaxRestockingFeeBpsCannotExceed100Percent");
        }
        env.storage()
            .instance()
            .set(&DataKey2::MaxRestockingFeeBps, &max_bps);
        events::emit_max_restocking_fee_set(&env, max_bps);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Returns the admin cap on restocking fees (default 2_000 bps).
    pub fn get_max_restocking_fee_bps(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey2::MaxRestockingFeeBps)
            .unwrap_or(DEFAULT_MAX_RESTOCKING_FEE_BPS)
    }

    /// Merchant sets a restocking fee deducted from approved refunds.
    /// `reason_code = None` sets the merchant default; `Some(code)` sets a
    /// reason-specific fee that overrides the default. A fee of 0 clears it.
    pub fn set_restocking_fee(
        env: Env,
        merchant: Address,
        reason_code: Option<u32>,
        fee_bps: u32,
    ) {
        Self::require_not_paused(&env);
        merchant.require_auth();

        if fee_bps > Self::get_max_restocking_fee_bps(env.clone()) {
            panic!("RestockingFeeExceedsCap");
        }

        let key = match reason_code {
            Some(code) => {
                if code > MAX_REASON_CODE {
                    panic!("Invalid reason code: must be 0-4");
                }
                DataKey2::MerchantReasonRestockingFee(merchant.clone(), code)
            }
            None => DataKey2::MerchantDefaultRestockingFee(merchant.clone()),
        };

        if fee_bps == 0 {
            env.storage().persistent().remove(&key);
        } else {
            env.storage().persistent().set(&key, &fee_bps);
            env.storage().persistent().extend_ttl(
                &key,
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );
        }

        events::emit_restocking_fee_set(&env, merchant, reason_code, fee_bps);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Returns the restocking fee (bps) that would apply to a refund for
    /// `merchant` with `reason_code`: the reason-specific fee if set, else the
    /// merchant default, else 0.
    pub fn get_restocking_fee_bps(env: Env, merchant: Address, reason_code: u32) -> u32 {
        env.storage()
            .persistent()
            .get(&DataKey2::MerchantReasonRestockingFee(
                merchant.clone(),
                reason_code,
            ))
            .or_else(|| {
                env.storage()
                    .persistent()
                    .get(&DataKey2::MerchantDefaultRestockingFee(merchant))
            })
            .unwrap_or(0)
    }

    /// Computes the restocking fee for a refund being approved, records it on
    /// the refund and releases the deducted amount to the merchant. Only
    /// merchant/admin approval paths call this; refunds resolved in the
    /// customer's favour via appeal or escalation are exempt.
    fn apply_restocking_fee(env: &Env, refund: &mut Refund) {
        let fee_bps = Self::get_restocking_fee_bps(
            env.clone(),
            refund.merchant.clone(),
            refund.reason_code,
        );
        // Re-apply the admin cap in case it was lowered after the merchant set the fee.
        let fee_bps = fee_bps.min(Self::get_max_restocking_fee_bps(env.clone()));
        if fee_bps == 0 {
            refund.restocking_fee = 0;
            return;
        }

        let fee = (refund.amount as u128 * fee_bps as u128 / 10_000) as i128;
        refund.restocking_fee = fee;
        if fee > 0 {
            let client = token::Client::new(env, &refund.token);
            client.transfer(&env.current_contract_address(), &refund.merchant, &fee);
            events::emit_restocking_fee_applied(
                env,
                refund.id,
                refund.merchant.clone(),
                fee_bps,
                fee,
            );
        }
    }

    // --- Feature: Product Recall Events ---

    /// Merchant declares a product recall covering `payment_ids`. Each payment
    /// must belong to the merchant and be settled. The total refund amount is
    /// locked from the merchant's reserve so customers can self-serve claims.
    pub fn declare_recall(
        env: Env,
        merchant: Address,
        recall_id_hash: BytesN<32>,
        payment_ids: Vec<u32>,
        refund_bps: u32,
        claim_deadline: u64,
    ) -> u32 {
        Self::require_not_paused(&env);
        merchant.require_auth();

        if payment_ids.is_empty() {
            panic!("RecallRequiresPayments");
        }
        if refund_bps == 0 || refund_bps > 10_000 {
            panic!("InvalidRecallRefundBps");
        }
        let now = env.ledger().timestamp();
        if claim_deadline <= now {
            panic!("RecallDeadlineMustBeInFuture");
        }

        let reserve_token: Address = env
            .storage()
            .instance()
            .get(&DataKey2::ReserveToken)
            .unwrap_or_else(|| panic!("Reserve token not configured"));

        let payment_contract_addr: Address = env
            .storage()
            .instance()
            .get(&DataKey::PaymentContractAddress)
            .expect("Payment contract not configured");
        let payment_client =
            payment_contract::PaymentContractClient::new(&env, &payment_contract_addr);

        let mut claim_amounts: Map<u32, i128> = Map::new(&env);
        let mut total: i128 = 0;
        for payment_id in payment_ids.iter() {
            if claim_amounts.contains_key(payment_id) {
                panic!("DuplicateRecallPayment");
            }
            let payment = payment_client
                .try_get_payment(&payment_id)
                .unwrap_or_else(|_| panic!("PaymentContractError: payment not found"))
                .unwrap_or_else(|_| panic!("PaymentContractError: payment not found"));
            if payment.merchant != merchant {
                panic!("RecallPaymentNotOwnedByMerchant");
            }
            if payment.status != payment_contract::PaymentStatus::Completed {
                panic!("RecallPaymentNotSettled");
            }
            if payment.token != reserve_token {
                panic!("RecallPaymentTokenMismatch");
            }
            let amount = (payment.amount as u128 * refund_bps as u128 / 10_000) as i128;
            claim_amounts.set(payment_id, amount);
            total += amount;
        }

        let reserve_key = DataKey2::MerchantReserveBalance(merchant.clone());
        let reserve: i128 = env.storage().persistent().get(&reserve_key).unwrap_or(0);
        if reserve - Self::reserve_locked(&env, &merchant) < total {
            panic!("InsufficientReserveForRecall");
        }
        env.storage().persistent().set(&reserve_key, &(reserve - total));
        env.storage().persistent().extend_ttl(
            &reserve_key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        let recall_id: u32 = env
            .storage()
            .instance()
            .get(&DataKey2::RecallCounter)
            .unwrap_or(0)
            + 1;
        env.storage()
            .instance()
            .set(&DataKey2::RecallCounter, &recall_id);

        let recall = Recall {
            recall_id,
            merchant: merchant.clone(),
            recall_id_hash: recall_id_hash.clone(),
            claim_amounts,
            refund_bps,
            claim_deadline,
            token: reserve_token,
            locked_amount: total,
            claimed_amount: 0,
            declared_at: now,
            closed: false,
        };
        Self::save_recall(&env, &recall);

        events::emit_recall_declared(
            &env,
            recall_id,
            merchant,
            recall_id_hash,
            payment_ids.len(),
            refund_bps,
            total,
            claim_deadline,
        );
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);

        recall_id
    }

    /// Customer claims their recall refund for `payment_id`. Only the payer of
    /// the payment may claim, once per payment, before the claim deadline.
    /// Recall claims are not counted towards the customer's abuse score.
    pub fn claim_recall_refund(env: Env, customer: Address, recall_id: u32, payment_id: u32) -> i128 {
        Self::require_not_paused(&env);
        customer.require_auth();

        let mut recall = Self::load_recall(&env, recall_id);
        if recall.closed {
            panic!("RecallClosed");
        }
        if env.ledger().timestamp() > recall.claim_deadline {
            panic!("RecallClaimDeadlinePassed");
        }
        let amount = recall
            .claim_amounts
            .get(payment_id)
            .unwrap_or_else(|| panic!("PaymentNotInRecall"));

        let claimed_key = DataKey2::RecallClaimed(recall_id, payment_id);
        if env.storage().persistent().has(&claimed_key) {
            panic!("RecallAlreadyClaimed");
        }

        let payment_contract_addr: Address = env
            .storage()
            .instance()
            .get(&DataKey::PaymentContractAddress)
            .expect("Payment contract not configured");
        let payment_client =
            payment_contract::PaymentContractClient::new(&env, &payment_contract_addr);
        let payment = payment_client
            .try_get_payment(&payment_id)
            .unwrap_or_else(|_| panic!("PaymentContractError: payment not found"))
            .unwrap_or_else(|_| panic!("PaymentContractError: payment not found"));
        if payment.customer != customer {
            panic!("OnlyPayerCanClaimRecall");
        }

        env.storage().persistent().set(&claimed_key, &true);
        env.storage().persistent().extend_ttl(
            &claimed_key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        recall.claimed_amount += amount;
        Self::save_recall(&env, &recall);

        // Track the recall payout against the payment's refunded total so the
        // payment cannot be over-refunded through the regular refund flow.
        let already_refunded: i128 = env
            .storage()
            .persistent()
            .get(&DataKey::RefundedAmount(payment_id))
            .unwrap_or(0);
        env.storage()
            .persistent()
            .set(&DataKey::RefundedAmount(payment_id), &(already_refunded + amount));
        env.storage().persistent().extend_ttl(
            &DataKey::RefundedAmount(payment_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        if amount > 0 {
            let client = token::Client::new(&env, &recall.token);
            client.transfer(&env.current_contract_address(), &customer, &amount);
        }

        events::emit_recall_refund_claimed(&env, recall_id, payment_id, customer, amount);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);

        amount
    }

    /// Merchant closes a recall after its claim deadline, releasing any
    /// unclaimed locked amount back to their reserve balance.
    pub fn close_recall(env: Env, merchant: Address, recall_id: u32) -> i128 {
        Self::require_not_paused(&env);
        merchant.require_auth();

        let mut recall = Self::load_recall(&env, recall_id);
        if recall.merchant != merchant {
            panic!("OnlyRecallMerchantCanClose");
        }
        if recall.closed {
            panic!("RecallClosed");
        }
        if env.ledger().timestamp() <= recall.claim_deadline {
            panic!("RecallClaimWindowOpen");
        }

        let unclaimed = recall.locked_amount - recall.claimed_amount;
        recall.closed = true;
        Self::save_recall(&env, &recall);

        if unclaimed > 0 {
            let reserve_key = DataKey2::MerchantReserveBalance(merchant.clone());
            let reserve: i128 = env.storage().persistent().get(&reserve_key).unwrap_or(0);
            env.storage()
                .persistent()
                .set(&reserve_key, &(reserve + unclaimed));
            env.storage().persistent().extend_ttl(
                &reserve_key,
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );
        }

        events::emit_recall_closed(&env, recall_id, merchant, unclaimed);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);

        unclaimed
    }

    /// View: recall record by ID.
    pub fn get_recall(env: Env, recall_id: u32) -> Recall {
        Self::load_recall(&env, recall_id)
    }

    /// View: whether `payment_id` has been claimed under `recall_id`.
    pub fn get_recall_claim_status(env: Env, recall_id: u32, payment_id: u32) -> bool {
        env.storage()
            .persistent()
            .has(&DataKey2::RecallClaimed(recall_id, payment_id))
    }

    fn load_recall(env: &Env, recall_id: u32) -> Recall {
        env.storage()
            .persistent()
            .get(&DataKey2::Recall(recall_id))
            .unwrap_or_else(|| panic!("RecallNotFound"))
    }

    fn save_recall(env: &Env, recall: &Recall) {
        let key = DataKey2::Recall(recall.recall_id);
        env.storage().persistent().set(&key, recall);
        env.storage().persistent().extend_ttl(
            &key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
    }

    /// Returns the `RefundPolicy` snapshot captured at the time a given refund
    /// was requested, regardless of any later policy updates.
    pub fn get_refund_policy_snapshot(env: Env, refund_id: u32) -> Option<RefundPolicy> {
        env.storage()
            .persistent()
            .get(&DataKey2::RefundPolicySnapshot(refund_id))
    }

    fn enforce_refund_policy(
        env: &Env,
        policy: &RefundPolicy,
        payment_created_at: u64,
        refund_amount: i128,
        payment_amount: i128,
        payment_tags: &Option<Vec<Symbol>>,
    ) {
        let elapsed_ledgers =
            (env.ledger().timestamp().saturating_sub(payment_created_at) / 5) as u32;
        if elapsed_ledgers > policy.eligible_window_ledgers {
            panic!("RefundOutsideWindow");
        }
        if refund_amount > (payment_amount as u128 * policy.max_refund_bps as u128 / 10_000) as i128
        {
            panic!("RefundAmountExceedsPolicy");
        }
        if let Some(tags) = payment_tags {
            for tag in tags {
                if Self::is_tag_excluded(&policy.excluded_tags, tag) {
                    panic!("PaymentTagExcluded");
                }
            }
        }
    }

    fn is_tag_excluded(excluded: &Vec<Symbol>, tag: Symbol) -> bool {
        for t in excluded {
            if t == tag {
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod test;

#[cfg(test)]
mod test_token_whitelist;

#[cfg(test)]
mod test_counter_offer;

#[cfg(test)]
mod test_reserve_fund;

#[cfg(test)]
mod test_evidence_window;

#[cfg(test)]
mod test_required_evidence;

#[cfg(test)]
mod test_escalation;

#[cfg(test)]
mod test_abuse_score;

#[cfg(test)]
mod test_cross_contract_refund;

#[cfg(test)]
mod test_deadline_boundaries;

// Disabled: written against an older API (`initialize(admin)`,
// `set_escrow_contract_address`, `request_refund(customer, merchant, ...)`,
// u32 voucher expiry) and does not compile. Port it to the payment-backed
// setup used by the other test modules before re-enabling.
#[cfg(any())]
mod test_store_credit;

#[cfg(test)]
mod test_store_credit_conversion;

#[cfg(test)]
mod test_getters;

#[cfg(test)]
mod test_delegates;

#[cfg(test)]
mod test_appeal;

#[cfg(test)]
mod test_appeal_fee;

#[cfg(test)]
mod test_prorated_refund;

#[cfg(test)]
mod test_restocking_fee;

#[cfg(test)]
mod test_shipping_refund;

#[cfg(test)]
mod test_recall;

#[cfg(test)]
mod test_auto_approve_whitelist;

#[cfg(test)]
mod test_fraud_score;

#[cfg(test)]
mod test_reason_auto_approve;

#[cfg(test)]
mod test_refund_multisig;

#[cfg(test)]
mod test_delegate_caps;

#[cfg(test)]
mod test_delegate_daily_caps;

#[cfg(test)]
mod test_revoke_approval;

#[cfg(test)]
mod test_installments;

#[cfg(test)]
mod test_preferred_token_refund;
mod test_merchant_refund_rate;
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
