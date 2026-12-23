use soroban_sdk::{
    contracttype, Address, BytesN, Map, String, Symbol, Vec,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[contracttype]
pub enum PayoutStrategy {
    RoundRobin = 0,
    AdminAssigned = 1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[contracttype]
pub enum DistributionType {
    Equal = 0,
    Proportional = 1,
    Weighted = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[contracttype]
pub enum VotingMode {
    Equal = 0,
    WeightedByContributions = 1,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RoscaConfig {
    pub strategy: PayoutStrategy,
    pub custom_order: Option<Vec<Address>>,
    pub penalty_amount: i128,
    pub exit_penalty_bps: u32,
    pub collective_goal: Option<i128>,
    pub member_goals: Option<Map<Address, i128>>,
    /// Protocol fee in basis points (e.g., 100 = 1%, 500 = 5%). Max 500 bps.
    pub fee_bps: u32,
    /// Address that receives protocol fees
    pub fee_recipient: Option<Address>,
    /// Number of consecutive missed rounds before suspension (default: 3)
    pub max_defaults: u32,
    /// Additional ledgers before penalties are applied after deadline (ledger-mode groups).
    pub grace_period_ledgers: u32,
    pub use_timestamp_schedule: bool,
    pub round_duration_seconds: u64,
    pub max_members: Option<u32>,
    pub skip_fee: i128,
    pub max_skips_per_cycle: u32,
    pub voting_mode: VotingMode,
    /// Late fee in basis points applied to contributions during the grace period.
    /// Collected from the late contributor and distributed to on-time members.
    /// 0 = no late fee (grace period is free). Max 1000 bps (10%).
    pub late_fee_bps: u32,
    /// Grace period duration in seconds (timestamp-based schedule).
    /// Used when use_timestamp_schedule = true. 0 = no grace period.
    pub grace_period_seconds: u64,
    /// Enable the slot auction mechanism for this group.
    /// When true, an auction opens at the start of each new cycle.
    pub auction_enabled: bool,
    /// Number of ledger timestamps (seconds) the bidding window stays open.
    /// Ignored when auction_enabled = false.
    pub auction_window_ledgers: u64,
    /// Enable verifiable on-chain payout order randomization (#315)
    pub randomize_payout_order: bool,
    /// Enable emergency reserve for this group (#313)
    pub reserve_enabled: bool,
    /// Surcharge percentage (bps) on each contribution routed to emergency reserve (#313)
    pub reserve_contribution_bps: u32,
    /// Admin commission in basis points, deducted from each round payout and
    /// paid to the admin. Capped at `MAX_ADMIN_COMMISSION_BPS`. 0 = none.
    /// Changed after creation only through a `ChangeAdminCommission` proposal.
    pub admin_commission_bps: u32,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GroupInfo {
    pub members: Vec<Address>,
    pub contribution_amount: i128,
    pub token: Address,
    pub current_round: u32,
    pub total_rounds: u32,
    pub paid_members: Vec<Address>,
    pub next_recipient: Address,
    /// Timestamp (seconds) by which all contributions for the current round must be received.
    pub round_deadline: u64,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PayoutRecord {
    pub recipient: Address,
    pub amount: i128,
}

/// A defaulter's penalty that has been deferred via `request_penalty_grace`
/// and is awaiting processing by `process_pending_penalties`/`apply_penalty` (#556).
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingPenaltyInfo {
    /// Round in which the penalty deferral was requested.
    pub round: u32,
    /// Penalty amount (in the group's contribution token) that will be
    /// charged once the penalty is processed.
    pub penalty_amount: i128,
    /// Ledger timestamp after which the grace period has elapsed and the
    /// penalty becomes eligible for processing.
    pub grace_expires_at: u64,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExitRequest {
    pub member: Address,
    pub rounds_contributed: u32,
    /// Computed dynamically in `approve_exit` from rounds_contributed, payout history, and
    /// exit_penalty_bps; not stored at request time.
    pub refund_amount: i128,
    pub approved: bool,
}

/// Pending voluntary exit with a deferred effective ledger (#792).
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VoluntaryExitRequest {
    /// Ledger sequence at which `finalize_voluntary_exit` becomes callable.
    pub effective_ledger: u32,
    /// Round snapshot at request time (used for penalty computation on finalize).
    pub rounds_contributed: u32,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MemberStatus {
    pub is_member: bool,
    pub is_suspended: bool,
    pub is_exited: bool,
    pub contributions_this_round: i128,
    pub has_paid_this_round: bool,
    pub default_count: u32,
    pub lifetime_contributions: i128,
    pub claimable_rewards: i128,
}

/// A member's cumulative cash position across all cycles, in the group's
/// base token. Returned by `get_member_net_position`.
///
/// `net = received + bonuses - contributed - penalties`. Outstanding loan
/// principal is reported separately and is not part of `net`: a disbursed
/// loan adds cash and an equal liability, and repayment removes both. The
/// member's token balance change therefore equals `net + outstanding_loans`.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MemberNetPosition {
    /// Lifetime base-token contributions.
    pub contributed: i128,
    /// Sum of payouts credited to the member (member payout history).
    pub received: i128,
    /// Penalties charged and not waived.
    pub penalties: i128,
    /// Member reward claims plus streak bonuses claimed.
    pub bonuses: i128,
    /// Principal still owed on the member's emergency loan.
    pub outstanding_loans: i128,
    pub net: i128,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[contracttype]
pub enum ProposalType {
    PenaltyAppeal = 0,
    RuleChange = 1,
    MemberRemoval = 2,
    MaxMembersUpdate = 3,
    Reinstatement = 4, // #218
    MemberFreeze = 5,  // Member-initiated emergency freeze
    CharterUpdate = 6, // Replace the group charter after activation
    PayoutVestingUpdate = 7, // Change payout_vesting_ledgers after activation
    /// Extend the current round's contribution deadline. `execution_data`
    /// carries `extra_seconds`, bounded by `MaxRoundExtensionSeconds`.
    ExtendRound = 8,
    /// Waive `target_member`'s penalty for the round in `execution_data`.
    WaivePenalty = 9,
    MemberBan = 10,          // Ban target_member from rejoining the group
    HardshipReduction = 11,  // One-round contribution reduction covered by the emergency reserve
    /// Vote of no confidence: when passed, `target_member` replaces the admin.
    NoConfidence = 12,
    /// Change the group's contribution amount from the next cycle onward.
    ChangeContributionAmount = 13,
    /// Change the round duration (seconds) from the next round onward.
    /// `execution_data` carries the new duration, bounded by `set_round_duration_bounds`.
    ChangeRoundDuration = 14,
    /// Change the admin commission (bps) from the next payout onward.
    /// `execution_data` carries the new rate, bounded by `MAX_ADMIN_COMMISSION_BPS`.
    ChangeAdminCommission = 15,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[contracttype]
pub enum ProposalStatus {
    Pending = 0,
    Approved = 1,
    Rejected = 2,
    Executed = 3,
    /// #1290: Withdrawn by its creator or the admin before voting ended.
    /// Terminal: it can no longer be voted on or executed.
    Cancelled = 4,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Proposal {
    pub id: u32,
    pub proposal_type: ProposalType,
    pub creator: Address,
    pub description: String,
    pub target_member: Address,
    pub votes_for: i128,
    pub votes_against: i128,
    pub created_at: u64,
    pub deadline: u64,
    pub status: ProposalStatus,
    pub execution_data: Option<i128>,
    pub required_quorum: u32, // bps (e.g. 5100 = 51%)
    /// #1294: Optional hash of the off-chain discussion (forum thread, doc,
    /// IPFS CID digest...) so votes are verifiably linked to it.
    pub discussion_hash: Option<BytesN<32>>,
}

/// Storage key classification:
///
/// INSTANCE (config + active round state — bounded, shared TTL):
///   Admin, Members, PayoutOrder, Strategy, ContributionAmt, Token,
///   CurrentRound, PaidMembers, RoundDuration, RoundDeadline, Defaulters,
///   PenaltyAmount, DefaultCount, SuspendedMembers, ApprovedTokens,
///   RewardPool, TotalParticipations, MemberParticipation, ClaimedRewards,
///   RewardWeights, RewardDistType, ExitedMembers, ExitPenaltyBps,
///   IsPaused, PauseReason, PauseTimestamp, CollectiveGoal, TotalCollected,
///   MemberGoals, MemberCollected, MilestonesReached, ExchangeRates,
///   TokenLimits, ProposalCounter, Proposals, ProposalVotes,
///   VotingDeadline, QuorumPercentage, MemberContributions
///
/// PERSISTENT (unbounded growth — individual TTL per key):
///   RoundHistory — appended every round; must outlive instance TTL
///
/// TEMPORARY (short-lived in-progress state — auto-expires):\
///   ExitRequests — pending admin approval; no long-term retention needed
#[derive(Clone)]
#[contracttype]
pub enum DataKey {
    // --- Instance ---
    Admin,                   // Address
    Members,                 // Vec<Address>
    PayoutOrder,             // Vec<Address>
    Strategy,                // PayoutStrategy
    ContributionAmt,         // i128
    Token,                   // Address
    CurrentRound,            // u32
    PaidMembers,             // Vec<Address>
    RoundDuration,           // u64
    RoundDeadline,           // u64
    Defaulters,              // Vec<Address>
    PenaltyAmount,           // i128
    DefaultCount,            // Map<Address, u32>
    SuspendedMembers,        // Vec<Address>
    ApprovedTokens,          // Vec<Address>
    RewardPool,              // i128
    TotalParticipations,     // u32
    MemberParticipation,     // Map<Address, u32>
    ClaimedRewards,          // Map<Address, i128>
    RewardWeights,           // Map<Address, u32>
    RewardDistType,          // DistributionType
    ExitedMembers,           // Vec<Address>
    ExitPenaltyBps,          // u32 (basis points, e.g. 1000 = 10%)
    Paused,                  // bool (global pause alias)
    IsPaused,                // bool
    PauseReason,             // String
    PauseTimestamp,          // u64
    CollectiveGoal,          // i128
    TotalCollected,          // i128
    MemberGoals,             // Map<Address, i128>
    MemberCollected,         // Map<Address, i128>
    MilestonesReached,       // Vec<u32> (e.g. 25, 50, 75, 100)
    ExchangeRates,           // Map<Address, i128>
    TokenLimits,             // Map<Address, i128>
    ProposalCounter,         // u32
    Proposals,               // Map<u32, Proposal>
    ProposalVotes,           // Map<u32, Map<Address, bool>>
    VotingDeadline,          // u64
    QuorumPercentage,        // u32 (e.g., 51 for 51%)
    MemberContributions,     // Map<Address, i128> cumulative per round
    FeeBps,                  // u32 — protocol fee in basis points
    MaxDefaults,             // u32 — suspension threshold
    RoundDeadlineTimestamp,  // u64
    MaxMembers,              // u32
}

/// Overflow key enum — DataKey is capped at 50 variants by the soroban XDR limit.
/// Less-frequently-used instance keys go here.
#[derive(Clone)]
#[contracttype]
pub enum DataKey2 {
    // Preserved discriminants for keys moved from `DataKey` to maintain storage slot identity.
    ProposedAdmin = 40,      // Address — proposed new admin (pending acceptance)
    ContractVersion = 41,    // u32
    FeeRecipient = 43,       // Address — receives protocol fees
    UseTimestampSchedule = 45,    // bool
    RoundDurationSeconds = 46,    // u64
    MemberTiers = 49,             // Map<Address, u32>

    InsurancePool = 50,
    InsuranceContributionBps = 51,
    SkipFee = 52,
    MaxSkipsPerCycle = 53,
    SkipRequests = 54,
    MemberSkips = 55,
    QuorumConfig = 56,
    VotingMode = 57,
    ReinvestPreference = 58,
    ExitRequests = 59,
    TokenWhitelistContract = 60,
    CycleRecordRetentionWindow = 62,
    CycleStartTimestamps = 64,
    EmergencyPayoutConfig = 65,
    EmergencyPayoutRequests = 66,
    EmergencyPayoutVotes = 67,
    EmergencyPayoutCount = 68,
    EmergencyPayoutApproved = 69,
    GroupStatus = 70,
    DissolutionConfig = 71,
    DissolutionVotes = 72,
    DissolutionVoteCount = 73,
    DissolutionDeadline = 74,
    SlotSwapCounter = 75,
    SlotSwaps = 76,
    SlotSwapRequiresAdmin = 77,
    SlotSwapExpirySeconds = 78,
    InsuranceCoverageMode = 79,
    InsuranceClaims = 80,
    ReinstatementFee = 81,
    PendingReinstatementFee = 82,
    ActiveReinstatementProposal = 83,
    Waitlist = 84,
    CatchUpDebt = 85,
}

/// Overflow key enum for merge and round-duration keys (#230, #227).
#[derive(Clone)]
#[contracttype]
pub enum DataKey4 {
    MergeProposalCounter = 86,
    MergeProposals = 87,
    GroupMergedInto = 88,
    CycleBonusAmount = 89,
    PendingRoundDuration = 90,
    MinRoundDuration = 91,
    MaxRoundDuration = 92,
    StartAt = 93,
    GroupActivationEmitted = 94,
    GracePeriodLedgers = 95,
    PendingPenalties = 96,
    LastRoundDeadline = 97,
    CoSigners = 98,
    CoSignerWindowLedgers = 99,
    /// Count of consecutive `close_round` calls since the last `finalize_round`.
    /// Guards against an admin repeatedly calling `close_round` instead of
    /// `finalize_round`, which would advance rounds without ever paying out
    /// the pot or recording audit trail / receipts / cycle bonuses.
    UnfinalizedRoundStreak = 100,
    /// Insurance pool low-balance alert threshold.
    InsurancePoolLowThreshold = 101,
    /// Admin-configured notice period (ledgers) before voluntary exit takes effect (#792).
    ExitNoticeLedgers = 102,
    /// Pending voluntary exit requests: Map<Address, VoluntaryExitRequest> (#792).
    VoluntaryExitRequests = 103,
    /// Per-member prepaid contribution balance: Map<Address, i128> (#790).
    PrepaidBalances = 104,
}

/// Waitlist ordering mode (#456).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[contracttype]
pub enum WaitlistMode {
    /// First-in-first-out; earliest `joined_at` is promoted first (default).
    Fifo = 0,
    /// Highest `PersistentKey::ReputationScores` candidate is promoted first.
    ReputationWeighted = 1,
}

/// Overflow key enum — DataKey2 is capped at 50 variants by the soroban XDR limit.
#[derive(Clone)]
#[contracttype]
pub enum DataKey3 {
    // #315: Payout Order Randomization
    RandomizePayoutOrder,    // bool — enable randomization for this group
    PayoutOrderSeed,         // BytesN<32> — seed for Fisher-Yates shuffle
    PayoutOrderFinalized,    // bool — track if order has been finalized
    // #352: Contribution Rebalancing
    BasePoolTarget,          // i128 — immutable payout target per cycle (initial_members × contribution_amount)
    CoSignerWindowStart,     // Map<Address, u32> — member → ledger when window opened (#240)
    ProxyAuthorizations,     // Map<(u32, Address), ProxyAuthorization> — (group_id, member)
    IsFrozen,                // bool — group is frozen by contract-level admin (#236)
    // #267: Tiered Contribution Levels
    GroupTiers,              // Vec<Tier> — named tier definitions
    MemberTierIndex,         // Map<Address, u32> — member → tier_id
    PendingTierChange,       // Map<Address, u32> — queued tier changes for next cycle
    // #269: On-Chain Member Credit Score
    ScoreWeights,            // ScoreWeights — admin-configurable scoring formula weights
    MinCreditScore,          // i128 — minimum score required to join this group
    // #398: Contribution-weight voting delegation
    ContribDelegations,      // Map<Address, ContribDelegationRecord>
    // Member freeze proposal context
    MemberFreezeReasons,     // Map<u32, BytesN<32>> — proposal_id -> freeze reason hash
    // #390: Timestamp-mode grace period
    GracePeriodSeconds,      // u64 — grace window in seconds (used when UseTimestampSchedule=true)
    // Reputation-gated fee discount
    RepFeeDiscount,
    // Slot Auction
    AuctionEnabled,
    AuctionWindowLedgers,
    AuctionOpenUntil,
    AuctionBids,
    AuctionRound,
    // Cross-Group Migration
    MigrationRequests,
    IncomingMigrations,
    MigratedMembers,
    VacantSlots,
    // #313: Emergency Liquidity Reserve
    ReserveEnabled,
    EmergencyReserveBalance,
    EmergencyLoanCounter,
    EmergencyLoan(u32),
    MemberOutstandingLoan(Address),
    // #314: Group treasury
    TreasuryConfig,
    TreasuryBalance,
    TreasuryRoundProposal(u32),
    TreasuryRoundVotes(u32, Address),
    // #331: Group Split
    SplitProposalCounter,
    SplitProposals,
    SplitConfirmationWindow,
    // #356: Penalty-Based Slot Demotion
    LateContributionCount,
    LateContribThreshold,
    // #359: Savings goal milestone reward pool
    SavingsRewardPool,
    SavingsMilestonesClaimed(u32, Address),
    // #375: Sealed-bid (commit-reveal) slot auction
    SealedAuction,
    SlotBidCommit(u32, Address),
    SealedCommitters(u32),
    SealedRevealedBids(u32),
    // Co-payer contribution splitting
    CoPayerSplits(Address),
    // NFT-style contribution receipts
    ContributionReceiptCounter,
    ContributionReceipt(u32),
    MemberReceiptIds(Address),
    // #456: Waitlist priority ordering mode
    WaitlistPriorityMode,       // WaitlistMode — settable by admin
}

/// Overflow key enum — DataKey3 is capped at 50 variants by the soroban XDR limit.
#[derive(Clone)]
#[contracttype]
pub enum DataKey5 {
    // #454: Collective goal reward pool
    GoalRewardPool,             // i128 — funded by admin, distributed once collective_goal is reached
    GoalRewardDistributed,
    // #544: per-cycle CycleRecord storage, keyed by cycle_number, replacing
    // the single CycleRecords blob so lookups/writes are O(1) instead of
    // requiring the whole history to be deserialized on every call.
    CycleRecordEntry(u32),
    // #544: per-cycle archived CycleRecord storage (temporary), keyed by
    // cycle_number, replacing the single ArchivedCycleRecords blob.
    ArchivedCycleRecordEntry(u32),
    // #544: smallest cycle_number not yet archived, so `archive_old_records`
    // can find archival candidates without scanning every persisted cycle.
    OldestPersistentCycle,

    // ── Scoped Co-Admin Role ──────────────────────────────────────────────────
    /// Map<Address, CoAdminRecord> — all registered co-admins and their scopes.
    CoAdmins,
    /// Set of permissions granted to each co-admin: Map<Address, Vec<CoAdminPermission>>.
    CoAdminPermissions,

    // ── Concurrent Group Membership Cap ──────────────────────────────────────
    /// u32 — max number of groups a single address may be concurrently active in.
    /// 0 = unlimited (default).
    MaxConcurrentMemberships,
    /// Map<Address, u32> — tracks how many concurrent active groups each address
    /// is currently a member of.
    MembershipCount,

    // ── Group Cloning ─────────────────────────────────────────────────────────
    /// Option<GroupCloneRecord> — metadata written when this contract was created
    /// by cloning another group.  None when the group was created from scratch.
    CloneOrigin,

    // ── Payout Beneficiary Nomination ─────────────────────────────────────────
    /// Address — the beneficiary nominated by a member to receive their payout.
    PayoutBeneficiary(Address),

    // ── Group Charter ─────────────────────────────────────────────────────────
    /// GroupCharter — current charter (hash + URI + version). Absent = no charter.
    GroupCharter,
    /// u32 — latest charter version acknowledged by an address (persistent).
    CharterAck(Address),
    /// (BytesN<32>, String) — charter awaiting a `CharterUpdate` proposal (persistent).
    PendingCharter(u32),

    // ── Membership Succession ─────────────────────────────────────────────────
    /// u32 — consecutive missed contributions that allow a successor to claim.
    SuccessionTriggerRounds,
    /// Map<Address, u32> — consecutive rounds each member has missed.
    ConsecutiveMisses,
    /// SuccessorDesignation — member → designated successor (persistent).
    Successor(Address),
    /// Address — successor → the member whose slot they took over (persistent).
    SucceededFrom(Address),

    // ── Contribution Streak Bonus ─────────────────────────────────────────────
    /// u32 — share of the streak pool allocated per qualifying member, in bps.
    StreakBonusBps,
    /// i128 — funded streak bonus balance not yet allocated to a cycle.
    StreakBonusPool,
    /// i128 — allocated to completed cycles but not yet claimed.
    StreakBonusAllocated,
    /// Vec<Address> — members at the start of a cycle (persistent).
    StreakRoster(u32),
    /// Vec<Address> — members whose streak broke during a cycle (persistent).
    StreakBroken(u32),
    /// StreakCycleAllocation — eligible members and per-member share (persistent).
    StreakAllocation(u32),
    /// bool — (cycle, member) has claimed their streak bonus (persistent).
    StreakClaimed(u32, Address),

    // ── Payout Vesting ────────────────────────────────────────────────────────
    /// u32 — ledgers over which each round payout vests (0 = lump sum).
    PayoutVestingLedgers,
    /// VestingRecord — a member's current vesting payout (persistent).
    VestingRecord(Address),
    /// i128 — base-token balance locked in vesting records.
    VestingLocked,
    /// u32 — vesting period awaiting a `PayoutVestingUpdate` proposal (persistent).
    PendingVestingLedgers(u32),

    // ── Payout Holdback ───────────────────────────────────────────────────────
    /// u32 — share of each payout withheld until the recipient's remaining
    /// contributions for the cycle are made, in bps (0 = disabled, max 5000).
    PayoutHoldbackBps,
    /// HoldbackRecord — amount withheld from (member, cycle)'s payout (persistent).
    Holdback(Address, u32),
    /// Map<Address, u32> — member → cycle of their newest unsettled holdback.
    HoldbackOpen,
    /// i128 — base-token balance withheld in unsettled holdbacks.
    HoldbackLocked,

    // ── Maximum Cycle Count ───────────────────────────────────────────────────
    /// u32 — number of cycles after which the group completes. Absent = unlimited.
    MaxCycles,

    // ── Member Ban List ───────────────────────────────────────────────────────
    /// BytesN<32> — reason hash for a banned address (persistent). Absent = not banned.
    Banned(Address),

    // ── Member Payout History (#1028) ─────────────────────────────────────────
    /// u32 — number of payout entries recorded for a member (persistent).
    MemberPayoutCount(Address),
    /// MemberPayoutEntry — (member, index) → payout entry (persistent).
    MemberPayoutEntry(Address, u32),

    // ── Hardship Contribution Reduction (#1030) ───────────────────────────────
    /// HardshipRequest — proposal_id → hardship request (persistent).
    HardshipRequest(u32),
    /// u32 — (member, cycle) → proposal_id of the member's latest request (persistent).
    HardshipCycleRequest(Address, u32),
    /// HardshipRequest — (member, round) → approved reduction (persistent).
    HardshipReduction(Address, u32),
    /// Vec<Address> — round → members with an approved reduction (persistent).
    HardshipRoundMembers(u32),
    /// i128 — reserve funds drawn for approved reductions, not yet settled.
    HardshipEarmarked,

    // ── Payout Splits (#1123) ─────────────────────────────────────────────────
    /// Vec<(Address, u32)> — member → payout recipients and basis points.
    PayoutSplits(Address),

    // ── Contribution Amount Governance (#1127) ────────────────────────────────
    /// PendingContributionChange — amount scheduled for a future cycle.
    PendingContributionChange,

    // ── Payout Escrow Routing (#1124) ─────────────────────────────────────────
    /// Address — the ahjoor-escrow contract used for payout escrow routing.
    EscrowContract,
    /// PayoutEscrowTarget — member → pending escrow target for their payout.
    PayoutEscrowTarget(Address),
}

// ── Payout Escrow Routing ─────────────────────────────────────────────────────

/// A member's request to route their next ROSCA payout into an escrow
/// agreement with `seller` and `arbiter` by `deadline`.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PayoutEscrowTarget {
    pub seller: Address,
    pub arbiter: Address,
    pub deadline: u64,
}

// ── Contribution Amount Governance ───────────────────────────────────────────

/// A governance-approved contribution amount waiting for its target cycle.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingContributionChange {
    pub amount: i128,
    pub effective_cycle: u32,
    pub proposal_id: u32,
}

// ── Contribution Streak Bonus ─────────────────────────────────────────────────

/// Snapshot taken when a cycle completes: every member in `eligible` may claim
/// `per_member_amount` once.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StreakCycleAllocation {
    pub cycle: u32,
    pub eligible: Vec<Address>,
    pub per_member_amount: i128,
    pub claimed_count: u32,
}

/// View returned by `get_streak_status`.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StreakStatus {
    /// Cycle currently in progress (0-based).
    pub current_cycle: u32,
    /// `true` while the member is on the cycle roster with no late
    /// contribution, skip, missed round or emergency exit request.
    pub on_track: bool,
    /// Most recently completed cycle the member is eligible for and has not
    /// yet claimed, if any.
    pub claimable_cycle: Option<u32>,
    /// Amount claimable for `claimable_cycle` (0 when none).
    pub claimable_amount: i128,
}

// ── Payout Vesting ────────────────────────────────────────────────────────────

/// A round payout vesting linearly from `start` (ledger) over `duration`
/// ledgers. `covered` is the part of the unvested tail used to cover the
/// member's missed contributions; it is no longer claimable.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VestingRecord {
    pub member: Address,
    pub total: i128,
    pub released: i128,
    pub start: u32,
    pub duration: u32,
    pub covered: i128,
}

// ── Payout Holdback ───────────────────────────────────────────────────────────

#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HoldbackStatus {
    /// Withheld; releasable once the member's remaining contributions are made.
    Held = 0,
    /// Paid out to the member (or their payout beneficiary).
    Released = 1,
    /// Applied to a missed contribution; the rest went to the insurance pool.
    Forfeited = 2,
}

/// Share of a payout withheld from `member` in `cycle`. The member owes
/// contributions for rounds `payout_round + 1 ..= last_round`; once those are
/// made the holdback can be released.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HoldbackRecord {
    pub member: Address,
    pub cycle: u32,
    pub amount: i128,
    pub payout_round: u32,
    pub last_round: u32,
    /// Part of `amount` used to cover a missed contribution.
    pub covered: i128,
    /// Part of `amount` forfeited to the group's insurance pool.
    pub forfeited: i128,
    pub status: HoldbackStatus,
}

// ── Group Charter ─────────────────────────────────────────────────────────────

/// Off-chain rules document anchored by hash. `version` starts at 1 and is
/// bumped on every change; members must acknowledge the current version.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GroupCharter {
    pub version: u32,
    pub charter_hash: BytesN<32>,
    pub uri: String,
    pub set_at_ledger: u32,
}

// ── Membership Succession ─────────────────────────────────────────────────────

/// A member's designated successor. The successor must accept before they
/// can claim the slot.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SuccessorDesignation {
    pub member: Address,
    pub successor: Address,
    pub accepted: bool,
    pub designated_at_ledger: u32,
}

// ── Scoped Co-Admin Role ──────────────────────────────────────────────────────

/// Fine-grained permissions that can be delegated to a co-admin.
/// A co-admin may hold any non-empty subset of these.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[contracttype]
pub enum CoAdminPermission {
    /// Can call `add_member` / `remove_member`.
    ManageMembers = 0,
    /// Can call `suspend_member` / `reinstate_member` paths.
    SuspendMembers = 1,
    /// Can call `freeze_group` / `unfreeze_group`.
    FreezeGroup = 2,
    /// Can call `pause_contract` / `resume_contract`.
    PauseContract = 3,
    /// Can add / remove approved tokens and set exchange rates.
    ManageTokens = 4,
    /// Can update round configuration (duration, grace period, etc.).
    ManageRoundConfig = 5,
    /// Can update group metadata (name, category, description hash).
    ManageMetadata = 6,
}

/// Record stored per co-admin address.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CoAdminRecord {
    /// Address of the co-admin.
    pub co_admin: Address,
    /// The specific permissions granted to this co-admin.
    pub permissions: Vec<CoAdminPermission>,
    /// Ledger sequence at which this co-admin was added.
    pub added_at_ledger: u32,
    /// Whether this co-admin is currently active (admin can deactivate without removing).
    pub active: bool,
}

// ── Group Cloning ─────────────────────────────────────────────────────────────

/// Metadata that records the origin of a cloned group.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GroupCloneRecord {
    /// Address of the source contract that was cloned.
    pub source_contract: Address,
    /// Ledger sequence at which the clone was created.
    pub cloned_at_ledger: u32,
    /// Timestamp at which the clone was created.
    pub cloned_at_timestamp: u64,
    /// Address of the admin who initiated the clone.
    pub cloned_by: Address,
}

/// Field-by-field overrides applied on top of the source contract's config
/// during `clone_group`.  Every field is `Option<T>`: `None` means "inherit
/// from source", `Some(v)` means "use this value instead".
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GroupCloneOverrides {
    pub contribution_amount: Option<i128>,
    pub token: Option<Address>,
    pub round_duration: Option<u64>,
    pub fee_bps: Option<u32>,
    pub fee_recipient: Option<Address>,
    pub max_defaults: Option<u32>,
    pub grace_period_ledgers: Option<u32>,
    pub grace_period_seconds: Option<u64>,
    pub penalty_amount: Option<i128>,
    pub exit_penalty_bps: Option<u32>,
    pub skip_fee: Option<i128>,
    pub max_skips_per_cycle: Option<u32>,
    pub use_timestamp_schedule: Option<bool>,
    pub round_duration_seconds: Option<u64>,
    /// `VotingMode` discriminant (0 = Equal, 1 = WeightedByContributions).
    /// Stored as `u32` rather than `VotingMode` because contract-type enums
    /// with explicit discriminants can't be nested in `Option<T>` under
    /// soroban-sdk's XDR conversion machinery.
    pub voting_mode: Option<u32>,
    pub auction_enabled: Option<bool>,
    pub auction_window_ledgers: Option<u64>,
    pub max_members: Option<u32>,
    pub reserve_enabled: Option<bool>,
    pub reserve_contribution_bps: Option<u32>,
    /// `PayoutStrategy` discriminant (0 = RoundRobin, 1 = AdminAssigned). See
    /// `voting_mode` doc for why this is a raw discriminant, not the enum.
    pub strategy: Option<u32>,
    pub custom_order: Option<Vec<Address>>,
    pub collective_goal: Option<i128>,
    pub member_goals: Option<Map<Address, i128>>,
    pub late_fee_bps: Option<u32>,
    pub randomize_payout_order: Option<bool>,
}


// ── #330: Contribution Delegation ────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[contracttype]
pub enum ExpiryMode {
    Ledger = 0,
    Timestamp = 1,
}

/// Delegation record granting a proxy the right to act for a member.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContribDelegationRecord {
    pub proxy: Address,
    pub expiry: u64,
    pub expiry_mode: ExpiryMode,
}

// ── #331: Group Split ─────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[contracttype]
pub enum SplitProposalStatus {
    Pending = 0,
    Executed = 1,
    Expired = 2,
}

/// Proposal to divide one ROSCA group into two independent sub-groups.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SplitProposal {
    pub id: u32,
    pub group_a_members: Vec<Address>,
    pub group_b_members: Vec<Address>,
    pub split_reason_hash: BytesN<32>,
    pub confirmations: Vec<Address>,
    pub status: SplitProposalStatus,
    pub created_at_ledger: u32,
    pub expiry_ledger: u32,
}

/// Persistent storage keys — kept separate because DataKey was hitting
/// the 64-variant limit enforced by the `#[contracttype]` macro.
#[derive(Clone)]
#[contracttype]
pub enum PersistentKey {
    RoundHistory,              // Vec<PayoutRecord> — grows every round
    ReputationScores,          // Map<Address, i128> — cumulative member reliability score
    FreezeLog,                 // Vec<FreezeRecord> — append-only freeze audit log
    SnapshotLog,               // Vec<GroupSnapshot> — append-only snapshot log (#243)
    SnapshotByRound(u32),      // round_number → latest GroupSnapshot for that round
    LastSnapshotLedger,        // u32 — last snapshot ledger for spam guard (#243)
    MinSnapshotIntervalLedgers, // u32 — min interval between snapshots (#243)
    MemberCreditScores,        // Map<Address, MemberScore> — per-member credit score (#269)
    /// #364: Point-in-time cycle snapshot keyed by cycle number
    CycleSnapshot(u32),        // cycle_number → CycleSnapshotData
    /// #457: Ledger at which a member's credit score was last updated (cross-contract oracle)
    CreditScoreUpdatedAt(Address), // u32 — ledger sequence of last credit score update
}

/// #364: Immutable point-in-time snapshot of group state at cycle end.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CycleSnapshotData {
    pub cycle_number: u32,
    pub members: Vec<Address>,
    pub contribution_amounts: Map<Address, i128>,
    pub payout_queue: Vec<Address>,
    pub pool_balance: i128,
    pub timestamp: u64,
    pub snapshot_hash: BytesN<32>,
}

/// Record of a single freeze/unfreeze cycle for a group.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FreezeRecord {
    pub frozen_at_ledger: u32,
    pub frozen_by: Address,
    pub reason_hash: BytesN<32>,
    pub unfrozen_at_ledger: Option<u32>,
    pub resolution_hash: Option<BytesN<32>>,
}

/// On-chain group state snapshot for immutable audit (#243).
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GroupSnapshot {
    pub snapshot_id: u32,
    pub taken_at_ledger: u32,
    pub taken_by: Address,
    pub round_number: u32,
    pub pooled_balance: i128,
    pub member_statuses: Vec<MemberStatus>,
    pub payout_order: Vec<Address>,
    pub state_hash: BytesN<32>,
}

// #240: Co-Signer Guarantee

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[contracttype]
pub enum CoSignerStatus {
    Pending = 0,   // set by member, not yet accepted
    Active = 1,    // accepted by co-signer
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CoSignerRecord {
    pub co_signer: Address,
    pub status: CoSignerStatus,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProxyAuthorization {
    pub proxy: Address,
    pub max_rounds: u32,
    pub used_rounds: u32,
}

// ── Audit Trail ────────────────────────────────────────────────────────────────

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContributionEntry {
    pub member: Address,
    pub amount: i128,
    pub timestamp: u64,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CycleRecord {
    pub cycle_number: u32,
    pub total_pool_amount: i128,
    pub payout_recipient: Address,
    pub payout_amount: i128,
    pub contributions: Vec<ContributionEntry>,
    pub defaulters: Vec<Address>,
    pub skippers: Vec<Address>,
    pub penalties_collected: i128,
    pub fee_collected: i128,
    pub insurance_drawn: i128,
    pub cycle_start_timestamp: u64,
    pub cycle_end_timestamp: u64,
}

// --- Emergency Payout Types ---

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EmergencyPayoutRequest {
    pub requester: Address,
    pub reason_hash: BytesN<32>,
    pub created_at: u64,
    pub deadline: u64,
    pub votes_for: i128,
    pub votes_against: i128,
    pub executed: bool,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EmergencyPayoutConfig {
    pub emergency_quorum_bps: u32,      // e.g., 6667 = 66.67%
    pub vote_window_seconds: u64,       // how long voting lasts
    pub max_emergency_per_cycle: u32,   // max emergency payouts per cycle
}

// --- Emergency Liquidity Reserve Types (#313) ---

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EmergencyLoan {
    pub loan_id: u32,
    pub borrower: Address,
    pub amount: i128,
    pub created_at_ledger: u32,
    pub repayment_deadline_ledger: u32,
    pub repaid_amount: i128,
    pub defaulted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[contracttype]
pub enum GroupStatus {
    Active = 0,
    Dissolved = 1,
    /// Group was merged into another group; all further interactions are rejected.
    Merged = 2,
    /// Group was split into two sub-groups; no further operations permitted.
    Split = 3,
    /// Group ran its configured `max_cycles`; contributions are rejected.
    Completed = 4,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DissolutionConfig {
    pub dissolution_quorum_bps: u32,    // e.g., 7500 = 75%
    pub vote_window_seconds: u64,
}

/// #230: Merge proposal between two ROSCA groups.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MergeProposal {
    pub id: u32,
    pub group_a_admin: Address,
    pub group_b_id: u32,
    pub proposed_at: u64,
    pub accepted: bool,
}

// #213: Payout Slot Swap
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[contracttype]
pub enum SlotSwapStatus {
    Pending = 0,
    Accepted = 1,
    Rejected = 2,
    Executed = 3,
    Expired = 4,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SlotSwap {
    pub id: u32,
    pub initiator: Address,
    pub counterparty: Address,
    pub round_a: u32,
    pub round_b: u32,
    pub status: SlotSwapStatus,
    pub created_at: u64,
    pub expiry_at: u64,
    pub admin_approved: bool,
}

// #214: Insurance Coverage Mode & Claims
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[contracttype]
pub enum InsuranceCoverageMode {
    None = 0,
    Partial = 1,
    Full = 2,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InsuranceClaim {
    pub round: u32,
    pub defaulter: Address,
    pub amount_covered: i128,
}

// ── #267: Tiered Contribution Levels ──────────────────────────────────────────

/// A contribution tier definition — name, fixed contribution amount, and payout weight.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Tier {
    pub name: soroban_sdk::Symbol,
    pub contribution_amount: i128,
    pub payout_weight: u32,
}

// ── #269: On-Chain Member Credit Score ────────────────────────────────────────

/// Accumulated contribution-behaviour record for a member (#269).
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MemberScore {
    pub on_time_contributions: u32,
    pub late_contributions: u32,
    pub defaults: u32,
    pub early_exits: u32,
    pub groups_completed: u32,
    /// Computed numeric score derived from the above counters and ScoreWeights.
    pub score: i128,
}

/// Admin-configurable weights used to compute the credit score (#269).
/// Positive weights increase score; negative weights decrease it.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScoreWeights {
    pub on_time_weight: i128,
    pub late_weight: i128,
    pub default_weight: i128,
    pub exit_weight: i128,
    pub completion_weight: i128,
}

// ── Slot Auction (#slot-auction) ──────────────────────────────────────────────

/// A single bid placed during a slot auction.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SlotBid {
    /// The member who placed this bid.
    pub bidder: Address,
    /// The payout-order slot index the bidder wants to move into.
    pub desired_slot: u32,
    /// Amount of base token deposited as the bid.
    pub amount: i128,
    /// Ledger timestamp at which the bid was placed (used for tie-breaking).
    pub placed_at: u64,
}

// ── #375: Sealed-Bid (Commit-Reveal) Slot Auction ─────────────────────────────

/// #375: Configuration and live phase state for a commit-reveal sealed-bid
/// slot auction. A single struct keeps the auction's tunables and the current
/// phase deadlines together under one storage key.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SealedAuctionState {
    /// Whether sealed-bid auctions are enabled for this group.
    pub enabled: bool,
    /// Duration (seconds) of the commit phase once an auction is opened.
    pub commit_duration: u64,
    /// Duration (seconds) of the reveal phase that follows the commit phase.
    pub reveal_duration: u64,
    /// Minimum reserve price; the winning bid must strictly exceed this.
    pub min_reserve: i128,
    /// Round this auction targets (meaningful only while `open`).
    pub round: u32,
    /// Timestamp at which the commit phase closes.
    pub commit_until: u64,
    /// Timestamp at which the reveal phase closes.
    pub reveal_until: u64,
    /// Whether an auction is currently open (awaiting settlement).
    pub open: bool,
}

/// #375: A stored commitment for a single sealed bid.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SealedCommit {
    /// sha256(bid_amount.to_be_bytes() || salt) committed during the commit phase.
    pub commit_hash: BytesN<32>,
    /// Collateral deposited at commit time; also the upper bound on the bid the
    /// bidder may later reveal.
    pub deposit: i128,
    /// Whether this commitment has already been revealed.
    pub revealed: bool,
}

// ── Cross-Group Member Migration ───────────────────────────────────────────────

/// Approval state for a pending cross-group migration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[contracttype]
pub enum MigrationApprovalState {
    /// Neither admin has approved yet.
    Pending = 0,
    /// Source admin approved; waiting for destination admin.
    SourceApproved = 1,
    /// Destination admin approved; waiting for source admin.
    DestApproved = 2,
    /// Both admins approved — ready to execute.
    BothApproved = 3,
    /// Migration has been executed.
    Executed = 4,
}

/// A pending cross-group migration request stored on the **source** contract.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MigrationRequest {
    /// The member who wants to migrate.
    pub member: Address,
    /// Address of the destination group contract.
    pub to_group: Address,
    /// Slot index in the destination group's payout order.
    pub target_slot: u32,
    /// Approval state.
    pub state: MigrationApprovalState,
    /// Timestamp when the request was created.
    pub created_at: u64,
}

/// Contribution history summary carried from the source group to the destination.
/// Stored on the **destination** contract as a `MigratedMember` annotation.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MigratedMemberRecord {
    /// Address of the source group contract.
    pub from_group: Address,
    /// Number of rounds the member fully completed in the source group.
    pub rounds_completed: u32,
    /// Number of on-time (full, non-late) contributions in the source group.
    pub on_time_count: u32,
    /// Slot index assigned in this (destination) group.
    pub slot_index: u32,
    /// Timestamp when the migration was executed.
    pub migrated_at: u64,
}

/// Incoming migration approval stored on the **destination** contract.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IncomingMigration {
    /// The member being migrated in.
    pub member: Address,
    /// Address of the source group contract.
    pub from_group: Address,
    /// Slot index to insert the member at.
    pub target_slot: u32,
    /// Whether the destination admin has approved.
    pub dest_approved: bool,
}

/// Group treasury configuration (#314)
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TreasuryConfig {
    pub treasury_admin: Address,
    pub enabled: bool,
}

/// Treasury round proposal (#314)
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TreasuryRoundProposal {
    pub round_index: u32,
    pub purpose_hash: BytesN<32>,
    pub proposed_at: u64,
    pub votes_for: i128,
    pub votes_against: i128,
    pub confirmed: bool,
}

/// Members whose `MemberScore.score` >= `threshold` pay `discount_bps` fewer
/// protocol-fee basis points on their payout round (floor: 0 bps).
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RepFeeDiscountConfig {
    pub threshold: i128,
    pub discount_bps: u32,
}

/// A single co-payer who covers part of a member's ROSCA contribution.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CoPayerSplit {
    pub co_payer: Address,
    pub amount: i128,
}

/// NFT-style on-chain receipt minted when a round completes for each contributing member.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContributionReceipt {
    pub receipt_id: u32,
    pub member: Address,
    pub round: u32,
    pub amount_contributed: i128,
    pub token: Address,
    pub minted_at: u64,
    pub receipt_hash: BytesN<32>,
}

/// Aggregate read-only statistics returned by `get_group_analytics`.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GroupAnalytics {
    pub total_members: u32,
    pub active_members: u32,
    pub suspended_count: u32,
    pub exited_count: u32,
    pub current_round: u32,
    pub total_rounds: u32,
    pub paid_this_round: u32,
    pub defaulters_this_round: u32,
    pub total_contributions_collected: i128,
    pub avg_credit_score: i128,
    pub avg_reputation_score: i128,
    pub fee_bps: u32,
}

/// Overflow key enum — DataKey5 is capped at 50 variants by the soroban XDR limit.
#[derive(Clone)]
#[contracttype]
pub enum DataKey6 {
    // ── Cross-Group Member Obligations ────────────────────────────────────────
    /// Vec<Address> — other ROSCA group contracts `member` has linked to their
    /// obligation index (persistent). This contract is always included
    /// implicitly while the member is active here.
    MemberGroupIndex(Address),

    // ── Round Deadline Extension ──────────────────────────────────────────────
    /// u64 — maximum `extra_seconds` an `ExtendRound` proposal may request.
    /// 0 (default) disables member-voted extensions.
    MaxRoundExtensionSeconds,
    /// u32 — cycle in which the last `ExtendRound` proposal was applied.
    LastExtendedCycle,

    // ── Late-Fee Waiver ───────────────────────────────────────────────────────
    /// CollectedPenaltyRecord — penalty collected from (member, round) (persistent).
    CollectedPenalty(Address, u32),

    // ── Group Metadata ────────────────────────────────────────────────────────
    /// GroupMetadata — display name, category and description hash.
    GroupMetadata,

    // ── Private Groups / Join Requests ────────────────────────────────────────
    /// bool — when true, `request_to_join` is required instead of a direct
    /// admin `add_member` call. Absent = false (open group).
    IsPrivate,
    /// Map<Address, u64> — pending join requests: requester → requested_at timestamp.
    JoinRequests,

    // ── Keeper Bounty ────────────────────────────────────────────────────────
    /// i128 — flat bounty paid (in the group's base token) to whoever calls
    /// `keeper_close_round` / `keeper_finalize_round` after the deadline.
    /// 0 (default) disables the bounty.
    KeeperBountyAmount,
    /// i128 — funded balance available to pay keeper bounties from.
    KeeperBountyPool,

    // ── Contribution Memo ────────────────────────────────────────────────────
    /// BytesN<32> — (member, round) → optional memo hash attached to that
    /// round's contribution (persistent; absent = no memo).
    ContributionMemo(Address, u32),

    // ── Reputation Registry ──────────────────────────────────────────────────
    /// Address — cross-contract reputation registry that credit score
    /// changes are reported to. Absent = reporting disabled.
    ReputationRegistry,

    // ── KYC Attestation ──────────────────────────────────────────────────────
    /// Address — KYC attestation issuer that must attest a member before they
    /// can join. Absent = no KYC requirement.
    KycIssuer,

    // ── Curator Role for Governance ───────────────────────────────────────────
    /// Map<Address, Curator> — registered curators who can propose without stake.
    Curators,
    /// Map<Address, u32> — curator → count of currently open proposals.
    CuratorOpenProposalCount,
    /// u32 — default max open proposals per curator (when not set on curator).
    DefaultCuratorMaxProposals,

    // ── Pause Registry ───────────────────────────────────────────────────────
    /// Address — global `ahjoor-pause-registry` consulted by `require_not_paused`.
    PauseRegistry,

    // ── Admin Commission ─────────────────────────────────────────────────────
    /// u32 — admin commission in basis points deducted from each round payout.
    /// Absent = 0 (no commission).
    AdminCommissionBps,

    // ── Protocol Fee Treasury ────────────────────────────────────────────────
    /// Address — `ahjoor-treasury` contract that round protocol fees are routed
    /// to. Absent = fees go to `FeeRecipient` (unchanged behaviour).
    Treasury,

    // ── Credit-Scored Insurance (#1291) ──────────────────────────────────────
    /// Vec<InsuranceScoreBand> — credit score bands (ascending `min_score`)
    /// scaling the base insurance contribution rate per member.
    InsuranceScoreBands,
}

/// #1291: Insurance pricing band. Members whose credit score is at least
/// `min_score` (and below the next band's `min_score`) pay the base insurance
/// rate scaled by `multiplier_bps` (10_000 = 1x).
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InsuranceScoreBand {
    pub min_score: i128,
    pub multiplier_bps: u32,
}

/// #1297: Result of `can_contribute`: `Ok`, or the reason `contribute`
/// would reject the same call.
#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContributeCheck {
    Ok,
    ContractPaused,
    GroupCompleted,
    GroupFrozen,
    GroupNotYetActive,
    GroupDissolved,
    InvalidAmount,
    ContributionWindowClosed,
    MemberExited,
    MemberBanned,
    NotAMember,
    CharterNotAcknowledged,
    AlreadyContributed,
    TokenNotApproved,
    TokenNotWhitelisted,
    ExchangeRateNotSet,
    ExceedsTokenLimit,
    InsufficientBalance,
    ExceedsRemainingContribution,
}

// ── Cross-Group Member Obligations ────────────────────────────────────────────

/// Outstanding contribution a member owes to one group for its current round.
/// `group_id` is the group's contract address (one group per contract).
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MemberObligation {
    pub group_id: Address,
    pub token: Address,
    pub amount_due: i128,
    pub deadline: u64,
}

// ── Late-Fee Waiver ───────────────────────────────────────────────────────────

/// Penalty collected from a member for a round, kept so it can be refunded by
/// an approved `WaivePenalty` proposal.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CollectedPenaltyRecord {
    pub member: Address,
    pub round: u32,
    /// Token the penalty was paid in (the group's base token).
    pub token: Address,
    /// Total collected for this (member, round).
    pub amount: i128,
    /// Net reputation change applied when the penalty was collected.
    pub reputation_delta: i128,
    /// Number of times the penalty was applied (each one added a default).
    pub applications: u32,
    pub refunded: bool,
}

// ── Group Metadata ────────────────────────────────────────────────────────────

/// Human-readable group metadata, editable by the admin.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GroupMetadata {
    pub name: String,
    pub category: Symbol,
    pub description_hash: BytesN<32>,
    pub updated_at_ledger: u32,
}

/// Public directory listing for this group.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GroupDirectoryEntry {
    pub group_id: Address,
    /// Zero or one entry. A `Vec` rather than `Option<GroupMetadata>` because
    /// soroban-sdk's XDR conversion can't nest contract structs in `Option<T>`.
    pub metadata: Vec<GroupMetadata>,
    pub status: GroupStatus,
    pub token: Address,
    pub contribution_amount: i128,
    pub member_count: u32,
    pub max_members: u32,
    pub current_round: u32,
}

// ── Member Payout History (#1028) ─────────────────────────────────────────────

/// One payout transfer a member received, returned by
/// `get_member_payout_history`.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MemberPayoutEntry {
    /// Cycle (0-based) the paid round belongs to.
    pub cycle: u32,
    /// Round (0-based, counted across cycles) that was paid out.
    pub round: u32,
    pub amount: i128,
    pub token: Address,
    /// Ledger sequence at which the payout was made.
    pub ledger: u32,
}

// ── Hardship Contribution Reduction (#1030) ───────────────────────────────────

/// A member's request to contribute `reduced_amount` instead of their full
/// contribution for one `round`, with `shortfall` drawn from the emergency
/// reserve once the `HardshipReduction` proposal is approved.
/// A member's request to contribute `reduced_amount` instead of their full
/// contribution for one `round`, with `shortfall` drawn from the emergency
/// reserve once the `HardshipReduction` proposal is approved.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HardshipRequest {
    pub proposal_id: u32,
    pub member: Address,
    pub round: u32,
    pub cycle: u32,
    pub reduced_amount: i128,
    pub shortfall: i128,
    pub approved: bool,
}

// ── Curator Role for Governance (#XXXX) ──────────────────────────────────────

/// Curator record: trusted reviewers who can propose without stake.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Curator {
    pub added_at: u64,
    pub max_open_proposals: u32,
    pub is_active: bool,
}

// ── Admin-Attested Offline (Cash) Contributions ───────────────────────────────

/// Status of an admin-attested offline contribution, pending the member's
/// on-chain confirmation before it counts toward their round requirement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[contracttype]
pub enum OfflineContributionStatus {
    /// Admin attested; awaiting the member's confirmation or rejection.
    Pending = 0,
    /// Member confirmed; amount credited toward their contribution.
    Confirmed = 1,
    /// Member rejected; escrowed funds returned to the attesting admin.
    Rejected = 2,
}

/// An admin's claim that `member` paid `amount` in cash (off-chain) for
/// `round`. The admin escrows the equivalent on-chain amount at attestation
/// time so the round pot stays solvent; the member's confirmation (or
/// rejection) settles that escrow.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OfflineContribution {
    pub member: Address,
    pub round: u32,
    pub amount: i128,
    pub attested_by: Address,
    pub attested_at_ledger: u32,
    pub status: OfflineContributionStatus,
}
