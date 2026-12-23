#![no_std]
use soroban_sdk::{contract, contracterror, contractimpl, contracttype, panic_with_error, token, Address, BytesN, Env, Map, String, Symbol, Vec};
use ahjoor_token_whitelist::TokenWhitelistClient;

// --- Storage TTL Constants ---
const INSTANCE_LIFETIME_THRESHOLD: u32 = 100_000;
const INSTANCE_BUMP_AMOUNT: u32 = 120_000;

const PERSISTENT_LIFETIME_THRESHOLD: u32 = 100_000;
const PERSISTENT_BUMP_AMOUNT: u32 = 120_000;
const DEADLINE_EXTENSION_PROPOSAL_WINDOW: u64 = 24 * 60 * 60;
const MAX_EVIDENCE_ENTRIES_PER_PARTY: u32 = 5;
const DEFAULT_DISPUTE_TIMEOUT_SECONDS: u64 = 7 * 24 * 60 * 60;
const DEFAULT_MAX_BATCH_ESCROWS: u32 = 10;
const DEFAULT_MAX_ORACLE_AGE_SECONDS: u64 = 300;
const DEFAULT_INSURANCE_TRIGGER_DAYS: u64 = 7;
const DEFAULT_MAX_TOPUP_MULTIPLIER: u32 = 3;
const DEFAULT_PARTIAL_RELEASE_RESPONSE_DEADLINE: u64 = 86400; // 1 day
/// #574: max number of status-transition entries retained per escrow; oldest are pruned.
const MAX_STATUS_HISTORY_ENTRIES: u32 = 20;
/// Default keeper reminder window: 1 hour before the response deadline.
const DEFAULT_REMINDER_WINDOW_SECONDS: u64 = 3_600;
/// Default cap on a single buyer `extend_deadline` call: 30 days.
const DEFAULT_MAX_DEADLINE_EXTENSION_SECONDS: u64 = 30 * 24 * 60 * 60;
/// Default cap on a single mutual force-majeure hold: 30 days.
const DEFAULT_MAX_FORCE_MAJEURE_HOLD_SECONDS: u64 = 30 * 24 * 60 * 60;
/// Maximum number of escrow IDs accepted in one `emit_response_reminders` call.
const MAX_REMINDER_BATCH_SIZE: u32 = 50;
/// Upper bound on the keeper reward paid out of `auto_release_expired` (5%).
const MAX_KEEPER_REWARD_BPS: u32 = 500;
/// Keeper reward is disabled unless the admin opts in via `set_keeper_reward_bps`.
const DEFAULT_KEEPER_REWARD_BPS: u32 = 0;

#[contracterror]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EscrowError {
    InvalidDeadline = 1,
    InvalidTrancheIndex = 2,
    TrancheAlreadyClaimed = 3,
    AlreadyInitialized = 4,
    AtLeastOneBuyerIsRequired = 5,
    DeadlineMustBeFuture = 6,
    BuyerContributionMustBePositive = 7,
    DuplicateBuyerInList = 8,
    BatchMustContainAtLeastOneEscrowConfig = 9,
    BatchSizeExceedsMaximum10Escrows = 10,
    OnlySellerCanMarkComplete = 11,
    EscrowIsNotActive = 12,
    NoInspectorSetUseReleaseEscrowDirectly = 13,
    EscrowIsNotAwaitingInspection = 14,
    OnlyAssignedInspectorCanSubmitReport = 15,
    OnlyBuyerOrSellerCanProposeInspectorReplacement = 16,
    NoInspectorSetEscrow = 17,
    OnlyAdminCanSetInspectorScoreThreshold = 18,
    MinScoreBpsExceedsMaximum = 19,
    OnlyAdminCanAppealInspectorRuling = 20,
    InspectorRulingAlreadyAppealedEscrow = 21,
    InspectorScoreBelowMinimumThresholdHighValueEscrow = 22,
    EscrowAmountMustBePositive = 23,
    DeadlineMustBeAfterMinLockUntil = 24,
    ArbiterFeeExceedsMaximum1000Bps = 25,
    IncompleteReleaseCondition = 26,
    ReleaseConditionThresholdMustBePositive = 27,
    InvalidReleaseComparison = 28,
    Maximum5SellersAllowed = 29,
    SellerAllocationsMustSumTo10000Bps = 30,
    DisputeTimeoutSecondsMustBePositive = 31,
    OnlyCurrentHolderCanTransferReceipt = 32,
    ActiveMilestoneInProgress = 33,
    InspectionPending = 34,
    OnlyListedBuyerCanApproveMultiBuyerRelease = 35,
    BuyerHasAlreadyApprovedRelease = 36,
    OnlyBuyerOrArbiterCanReleaseEscrow = 37,
    SellerVetoActive = 38,
    SellerVetoActive2 = 39,
    ConditionNotMet = 40,
    OnlyBuyerOrSellerCanWaiveCondition = 41,
    NoConditionalReleaseSetEscrow = 42,
    OnlyBuyerOrSellerCanSubmitEvidence = 43,
    MaximumEvidenceEntriesReachedParty = 44,
    OnlyBuyerCanSetRenewalAllowance = 45,
    AutoRenewIsNotEnabledEscrow = 46,
    OnlyBuyerCanCancelAutoRenew = 47,
    OnlyBuyerCanCancelAutoRenewal = 48,
    NoAutoRenewConfigSetEscrow = 49,
    ReleaseAmountMustBePositive = 50,
}

/// Extension error codes — split from EscrowError because #[contracterror]
/// is bounded by the soroban XDR 50-case limit.
#[contracterror]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EscrowErrorExt {
    ReleaseAmountExceedsEscrowBalance = 1,
    AtLeastOneMilestoneRequired = 2,
    TooManyMilestones = 3,
    MilestoneAmountMustBePositive = 4,
    NewMilestonesMustStartAsPending = 5,
    EscrowAlreadyTerminal = 6,
    OnlyBuyerOrArbiterCanApproveMilestones = 7,
    MilestoneIndexOutRange = 8,
    MilestoneNotPending = 9,
    OnlyBuyerOrSellerCanDisputeEscrow = 10,
    DisputeAmountOutOfRange = 11,
    BuyerPercentMustBeBetween0And100 = 12,
    EscrowIsNotDisputed = 13,
    OnlyArbiterCanResolveDispute = 14,
    EscrowIsNotCoolingOffState = 15,
    OnlyBuyerOrSellerCanFlagResolutionError = 16,
    CoolingOffWindowHasExpired = 17,
    ResolutionAlreadyFlagged = 18,
    CoolingOffWindowHasNotElapsed = 19,
    ResolutionIsFlaggedAdminMustReviewBeforeFinalization = 20,
    OnlyAdminCanClearResolutionFlags = 21,
    NoFlagToClear = 22,
    OnlyAdminCanConfigureCoolingOffPeriod = 23,
    FeeConfigurationExceedsEscrowAmount = 24,
    TimeoutMustBePositive = 25,
    MultiplierMustBePositive = 26,
    DeadlineMustBePositive = 27,
    DisputeAlreadyResolved = 28,
    DisputeTimeoutDeadlineHasNotPassedYet = 29,
    MaxOracleAgeMustBePositive = 30,
    InsuranceTriggerDaysMustBePositive = 31,
    InsuranceContributionMustBePositive = 32,
    OnlyBuyerOrSellerCanClaimInsurance = 33,
    InsuranceAlreadyClaimed = 34,
    AdminConfirmationRequired = 35,
    InsuranceTriggerPeriodNotReached = 36,
    EscrowTokenNotCoveredByInsurancePool = 37,
    InsurancePoolHasInsufficientBalance = 38,
    FeeExceedsMaximum200Bps = 39,
    WithdrawalAmountMustBePositive = 40,
    InsufficientAccruedFees = 41,
    ReleaseConditionNotMet = 42,
    EscrowHasNotExpiredYet = 43,
    OnlyBuyerOrSellerCanProposeDeadlineExtension = 44,
    CannotExtendDeadlineWhileEscrowIsDisputed = 45,
    NewDeadlineMustBeGreaterThanCurrentDeadline = 46,
    OnlyBuyerOrSellerCanAcceptDeadlineExtension = 47,
    ProposerCannotAcceptTheirOwnDeadlineExtension = 48,
    DeadlineExtensionProposalHasExpired = 49,
    OnlyBuyerOrSellerCanProposeAmendment = 50,
}

/// Extension error codes — split from EscrowError because #[contracterror]
/// is bounded by the soroban XDR 50-case limit.
#[contracterror]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EscrowErrorExt2 {
    CannotAmendTerminalEscrow = 1,
    NewAmountMustBePositive = 2,
    OnlyBuyerOrSellerCanSignAmendment = 3,
    AmendmentNonceMismatch = 4,
    AmendmentProposalHasExpired = 5,
    AmendmentRequiresBuyerAndSellerSignatures = 6,
    OnlyBuyerCanTopUpEscrow = 7,
    EscrowIsNotActiveOrAwaitingInspection = 8,
    AdditionalAmountMustBePositive = 9,
    TopUpLimitExceeded = 10,
    OnlySellerCanAcknowledgeTopUp = 11,
    OnlySellerCanRequestPartialRelease = 12,
    PartialReleaseOnlyAllowedActiveEscrow = 13,
    PartialReleaseAmountMustBePositive = 14,
    PartialReleaseAmountCannotExceedEscrowAmount = 15,
    RequestAlreadyPending = 16,
    OnlyBuyerCanApprovePartialRelease = 17,
    InvalidRequestID = 18,
    DelegateMustBeDifferentFromSeller = 19,
    SellerNotPartOfEscrow = 20,
    CanOnlyDelegateBeforeEscrowIsReleased = 21,
    OnlyBuyerCanRejectPartialRelease = 22,
    OnlySellerCanEscalatePartialRelease = 23,
    ResponseDeadlineNotYetPassed = 24,
    NewBuyerMustBeDifferentFromCurrentBuyer = 25,
    BuyerTransferOnlyAllowedActiveEscrows = 26,
    OnlyCurrentBuyerCanTransferBuyerRole = 27,
    OnlyBuyerOrSellerCanUpdateMetadata = 28,
    OnlyAdminCanUpgradeContract = 29,
    OnlyAdminCanMigrateContract = 30,
    MigrationAlreadyCompletedVersion = 31,
    UnlockAtMustBeFuture = 32,
    AlreadyClaimed = 33,
    OnlyBeneficiaryCanClaim = 34,
    UnlockTimeHasNotPassed = 35,
    EscrowNotActive = 36,
    PastUnlockTimeUseClaimTimelocked = 37,
    OnlyBuyerCanCancel = 38,
    DisputeActive = 39,
    OnlyAdminCanSetTokenWhitelistContract = 40,
    ContractAlreadyPaused = 41,
    ContractIsNotPaused = 42,
    TokenNotAllowed = 43,
    DeadlineDurationMustBePositive = 44,
    TemplateIsDeactivated = 45,
    ArbiterAlreadyPool = 46,
    ArbiterNotPool = 47,
    ArbiterPoolIsEmpty = 48,
    OnlyTemplateCreatorCanUpdate = 49,
    OnlyTemplateCreatorCanDeactivate = 50,
}

/// Extension error codes — split from EscrowError because #[contracterror]
/// is bounded by the soroban XDR 50-case limit.
#[contracterror]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EscrowErrorExt3 {
    TemplateAlreadyDeactivated = 1,
    InactivityReleaseIsNotEnabledEscrow = 2,
    OnlyEscrowSellerCanClaimInactivityRelease = 3,
    BuyerInactivityWindowHasNotElapsed = 4,
    PenaltyCannotExceed10000Bps = 5,
    ResponseWindowMustBePositive = 6,
    OnlyBuyerOrSellerCanRequestCancellation = 7,
    NoPendingCancellationEscrow = 8,
    InitiatorCannotAcceptTheirOwnCancellationRequest = 9,
    OnlyBuyerOrSellerCanAcceptCancellation = 10,
    InitiatorCannotRejectTheirOwnCancellationRequest = 11,
    OnlyBuyerOrSellerCanRejectCancellation = 12,
    ResponseWindowHasNotElapsed = 13,
    BountyAmountMustBePositive = 14,
    ClaimDeadlineMustBeFuture = 15,
    SubmissionDeadlineMustBeAfterClaimDeadline = 16,
    TokenNotWhitelisted = 17,
    BountyIsNotAvailableClaiming = 18,
    ClaimDeadlineHasPassed = 19,
    BountyIsNotClaimedStatus = 20,
    OnlyAssignedSolverCanSubmitWork = 21,
    SubmissionDeadlineHasPassed = 22,
    OnlyBuyerCanApproveSubmission = 23,
    NoSubmissionHasBeenMade = 24,
    OnlyBuyerCanRejectSubmission = 25,
    MaximumRejectionRoundsReached = 26,
    OnlyBuyerCanCancelBounty = 27,
    CannotCancelBountyCurrentState = 28,
    OnlyAdminCanSetMaxBountyRejectionRounds = 29,
    BountyMustHaveAtLeastOneMilestone = 30,
    BountyMustBeClaimedBeforeSubmittingMilestones = 31,
    OnlySolverCanSubmitMilestones = 32,
    MilestoneIndexOutBounds = 33,
    PreviousMilestoneNotYetVerified = 34,
    MilestoneIsNotAwaitingSubmission = 35,
    MilestoneIsNotAwaitingVerification = 36,
    OnlyBountyCreatorCanReplaceVerifier = 37,
    VerifierCanOnlyBeReplacedBeforeMilestoneIsSubmitted = 38,
    OnlyBuyerCanConfigureCollateralHealth = 39,
    MinCollateralRatioBpsOutOfRange = 40,
    TopUpAmountMustBePositive = 41,
    EscrowIsNotActiveOrUnderCollateralized = 42,
    OnlyBuyerCanConfigureMultiPartyApproval = 43,
    ApproversCountMustBeBetween2And10 = 44,
    ThresholdMustBeBetween1AndApproversCount = 45,
    CannotReconfigureApprovalsAlreadyProgress = 46,
    CallerIsNotAuthorizedApproverEscrow = 47,
    ApproverHasAlreadyApprovedEscrow = 48,
    ReleaseScheduleMustContainAtLeastOneTranche = 49,
    EachTrancheAmountMustBePositive = 50,
}

/// Extension error codes — split from EscrowError because #[contracterror]
/// is bounded by the soroban XDR 50-case limit.
#[contracterror]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EscrowErrorExt4 {
    EachTrancheUnlockAtMustBeFuture = 1,
    OnlyBeneficiarySellerCanClaimScheduledReleases = 2,
    EscrowIsNotClaimableState = 3,
    NoTranchesAreCurrentlyClaimable = 4,
    ContractIsPaused = 5,
    OnlyAdminCanPauseContract = 6,
    OnlyAdminCanResumeContract = 7,
    EscrowStillLocked = 8,
    OraclePriceIsStale = 9,
    InvalidOraclePrice = 10,
    InsufficientRenewalAllowance = 11,
    EscrowRenewalDurationMustBePositive = 12,
    OnlyAdminCanSetMaxTopUpBps = 13,
    CollateralForfeitBpsCannotExceed10000 = 14,
    AtLeastOneSellerRequired = 15,
    OnlySellerCanDepositCollateral = 16,
    EscrowIsNotAwaitingCollateral = 17,
    CollateralDepositWindowHasExpired = 18,
    RatingMustBeBetween1And5 = 19,
    RatingOnlyAllowedAfterEscrowIsReleasedOrResolved = 20,
    OnlyBuyerOrSellerCanSubmitRating = 21,
    RatingAlreadySubmittedEscrow = 22,
    OnlySellerCanSubmitDeliveryProof = 23,
    ProofSubmissionLockedEscrowIsUnderDispute = 24,
    InvalidDeliveryProof = 25,
    OnlyEscrowSellerCanRaiseVeto = 26,
    VetoCooldownActive = 27,
    OnlyBuyerCanApprove = 28,
    NoPendingSellerTransfer = 29,
    OnlyAdminCanSetVetoOverrideWindow = 30,
    WindowSecondsMustBePositive = 31,
    OnlyEscrowSellerCanCancelVeto = 32,
    VetoWindowElapsed = 33,
    OnlyAdminCanOverrideSellerVeto = 34,
    ActiveDisputeExists = 35,
    VetoWindowNotElapsed = 36,
    VetoWindowHasNotExpiredYet = 37,
    OnlyCurrentSellerCanInitiateTransfer = 38,
    EscrowMustBeActiveToTransferSellerRole = 39,
    OnlyBuyerCanVeto = 40,
    OnlyAdminCanSetVetoWindow = 41,
    ReleaseBpsMustBePositiveEachMilestone = 42,
    MilestoneReleaseBpsMustSumTo10000 = 43,
    OnlyEscrowSellerMaySubmitMilestones = 44,
    MilestoneMustBePendingOrRejectedToSubmit = 45,
    MilestoneMustBeSubmittedBeforeApproval = 46,
    OnlyEscrowBuyerMayRejectMilestones = 47,
    OnlySubmittedMilestoneCanBeRejected = 48,
    /// Caller is the winning party and may not flag a resolution error.
    OnlyLosingPartyCanFlagResolutionError = 49,
    /// #572: remove_arbiter batch input exceeds the maximum allowed length.
    ArbiterIdsBatchTooLarge = 50,
}

/// Extension error codes — split from EscrowErrorExt4 because #[contracterror]
/// is bounded by the soroban XDR 50-case limit.
#[contracterror]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EscrowErrorExt5 {
    /// Inspector must be an independent third party, not the buyer or seller.
    InspectorCannotBeBuyerOrSeller = 1,
    /// #800: min funding threshold must be positive when set.
    MinFundingThresholdMustBePositive = 2,
    /// #799: parent escrow does not exist.
    ParentEscrowNotFound = 3,
    /// #799: cannot link an escrow to itself as parent.
    CannotLinkEscrowToItself = 4,
    /// #797: creation bond must be positive when set.
    CreationBondMustBePositive = 5,
    /// #797: funding deadline ledgers must be positive when a creation bond is set.
    FundingDeadlineMustBePositive = 6,
    /// #797: abandonment bond cannot be claimed before the funding deadline.
    FundingDeadlineNotElapsed = 7,
    /// #797: escrow has already been funded; abandonment claim is invalid.
    EscrowAlreadyFunded = 8,
    /// #797: no creation bond is held for this escrow.
    NoCreationBond = 9,
    /// #797: escrow is not eligible for abandonment (wrong status).
    EscrowNotAbandonable = 10,
    /// #797/#800: deposit amount must be positive.
    DepositAmountMustBePositive = 11,
    /// The escrow's protocol fee has already been sponsored.
    FeeAlreadySponsored = 12,
    /// There is no protocol fee to sponsor for this escrow (fee is zero).
    NoProtocolFeeToSponsor = 13,
    /// The escrow is in a terminal state and cannot be sponsored.
    EscrowNotSponsorable = 14,
    /// #978: no eligible replacement arbiter in the pool.
    NoEligibleArbiter = 15,
    /// #978: only the currently assigned arbiter may recuse.
    OnlyAssignedArbiterCanRecuse = 16,
    /// #977: no open settlement offer for this escrow.
    NoSettlementOffer = 17,
    /// #977: the proposer cannot accept their own settlement offer.
    ProposerCannotAcceptOwnOffer = 18,
    /// #977: only buyer or seller may propose/accept a settlement.
    OnlyBuyerOrSellerCanSettle = 19,
    /// #977: settlement seller amount must be between 0 and escrowed amount.
    SettlementAmountOutOfRange = 20,
    /// #977: only the proposer may withdraw a settlement offer.
    OnlyProposerCanWithdrawSettlement = 21,
    /// #586: caller is not the buyer, seller, or arbiter of the escrow.
    NotAuthorizedToAttachDocument = 22,
    /// #586: the per-escrow document cap has been reached.
    DocumentsCapReached = 23,
    /// Revision request feature: only buyer can request revisions.
    OnlyBuyerCanRequestRevision = 24,
    /// Revision request feature: only active escrows can have revision requests.
    RevisionRequestOnlyAllowedActiveEscrow = 25,
    /// Revision request feature: maximum revision requests reached.
    MaximumRevisionRequestsReached = 26,
    /// Revision request feature: no pending revision request exists.
    NoPendingRevisionRequest = 27,
    /// Revision request feature: only seller can acknowledge revision.
    OnlySellerCanAcknowledgeRevision = 28,
    /// Revision request feature: invalid revision request ID.
    InvalidRevisionRequestID = 29,
    /// Revision request feature: revision response deadline not yet passed.
    RevisionResponseDeadlineNotPassed = 30,
    /// Keeper batch input exceeds the configured maximum.
    ReminderBatchTooLarge = 31,
    /// extend_deadline: caller must be the buyer.
    OnlyBuyerCanExtendDeadline = 32,
    /// extend_deadline: the new deadline must be strictly after the current one.
    NewDeadlineMustBeInFuture = 33,
    /// extend_deadline: the extension amount exceeds the configured cap.
    DeadlineExtensionExceedsCap = 34,
    /// extend_deadline: cannot extend deadline while a dispute is active.
    CannotExtendDeadlineDuringDispute = 35,
    /// set_keeper_reward_bps: value exceeds the configured maximum.
    KeeperRewardBpsExceedsMaximum = 36,
    /// Multi-asset escrow: the asset allocation list must contain at least one entry.
    AssetListCannotBeEmpty = 37,
    /// Multi-asset escrow: too many distinct assets in a single escrow.
    TooManyAssetsInEscrow = 38,
    /// Multi-asset escrow: the same token address appears more than once in the asset list.
    DuplicateTokenInAssetList = 39,
    /// Multi-asset escrow: each asset's amount must be positive.
    AssetAmountMustBePositive = 40,
    /// Multi-asset escrow: the escrow is not in an open status (Active or PartiallyReleased) for this action.
    MultiAssetEscrowNotActive = 41,
    /// Multi-asset escrow: only the buyer or arbiter may release the escrow.
    OnlyBuyerOrArbiterCanReleaseMultiAssetEscrow = 42,
    /// Multi-asset escrow: only the buyer or arbiter may refund the escrow.
    OnlyBuyerOrArbiterCanRefundMultiAssetEscrow = 43,
    /// Multi-asset escrow: the buyer may only self-refund after the deadline has passed.
    RefundNotYetAvailableBeforeDeadline = 44,
    /// #1257: fee discount tier has a score above the registry maximum or a discount above 100%.
    InvalidReputationFeeDiscountTier = 45,
    /// #1255: buyer already holds the maximum number of open disputes.
    MaxOpenDisputesPerBuyerReached = 46,
    /// #1255: only the admin may set the max open disputes per buyer.
    OnlyAdminCanSetMaxOpenDisputesPerBuyer = 47,
}

/// #1259: Error codes for arbiter evidence requests.
#[contracterror]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EscrowErrorExt6 {
    /// Only the escrow's assigned arbiter may request additional evidence.
    OnlyArbiterCanRequestEvidence = 1,
    /// Evidence can only be requested while the escrow is disputed.
    EvidenceRequestOnlyAllowedDisputedEscrow = 2,
    /// The requested party must be the buyer or the seller.
    EvidenceRequestedPartyMustBeBuyerOrSeller = 3,
    /// The response window must be a positive number of seconds.
    EvidenceResponseWindowMustBePositive = 4,
    /// An evidence request is already open (unanswered and not expired) for this escrow.
    EvidenceRequestAlreadyOpen = 5,
    /// There is no open evidence request for this escrow.
    NoOpenEvidenceRequest = 6,
    /// Only the party named in the evidence request may respond to it.
    OnlyRequestedPartyCanRespondToEvidenceRequest = 7,
    /// The response deadline for the evidence request has passed.
    EvidenceResponseDeadlinePassed = 8,
    /// The response deadline has not passed yet, so the request cannot expire.
    EvidenceResponseDeadlineNotPassed = 9,
    /// #1248: Only the admin may configure the swap router.
    OnlyAdminCanSetSwapRouter = 10,
    /// #1248: Max swap slippage must be between 0 and 10 000 bps.
    SwapSlippageBpsOutOfRange = 11,
    /// #1248: Only the escrow's seller may set its preferred payout token.
    OnlySellerCanSetPayoutToken = 12,
    /// #1248: The preferred payout token's swap pair is not allowlisted in the token whitelist.
    PayoutTokenSwapPairNotAllowed = 13,
    /// #1247: Only the admin may configure the fee treasury.
    OnlyAdminCanSetFeeTreasury = 14,
}

/// #1256: Error codes for buyer-required minimum seller ratings.
#[contracterror]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EscrowErrorExt7 {
    /// The seller's average rating is below the buyer's `min_seller_rating`.
    SellerRatingBelowMinimum = 1,
    /// The seller has no ratings and the buyer did not allow unrated sellers.
    UnratedSellerNotAllowed = 2,
}

/// Upfront advance (#1260), force-majeure hold (#1253) and multi-asset
/// dispute (#1249) error codes. Split out because `EscrowErrorExt5` is at
/// Soroban's 50-case limit.
#[contracterror]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum EscrowErrorExt8 {
    /// Upfront advance: advance_bps exceeds the admin maximum (or is >= 10_000).
    AdvanceBpsExceedsMaximum = 1,
    /// Upfront advance: only the seller may accept the escrow.
    OnlySellerCanAcceptEscrow = 2,
    /// Upfront advance: escrow was created without an advance.
    NoAdvanceConfigured = 3,
    /// Upfront advance: the advance has already been released to the seller.
    AdvanceAlreadyReleased = 4,
    /// A force-majeure hold is already active on this escrow.
    ForceMajeureHoldAlreadyActive = 5,
    /// No force-majeure hold is active on this escrow.
    NoActiveForceMajeureHold = 6,
    /// Only the escrow's buyer or seller may end a force-majeure hold.
    OnlyBuyerOrSellerCanEndForceMajeureHold = 7,
    /// Only the escrow's own buyer and seller may place a force-majeure hold.
    OnlyEscrowPartiesCanPlaceForceMajeureHold = 8,
    /// Deadlines cannot be changed while the escrow is on a force-majeure hold.
    CannotChangeDeadlineWhileOnForceMajeureHold = 9,
    /// Multi-asset escrow: a partial release must be between 1 and 10 000 bps.
    MultiAssetReleaseBpsOutOfRange = 10,
    /// Multi-asset escrow: the escrow is not in the Disputed status required for resolution.
    MultiAssetEscrowNotDisputed = 11,
    /// Multi-asset escrow: only the buyer or one of the sellers may dispute the escrow.
    OnlyBuyerOrSellerCanDisputeMultiAssetEscrow = 12,
    /// Multi-asset escrow: only the arbiter may resolve a dispute on the escrow.
    OnlyArbiterCanResolveMultiAssetDispute = 13,
}

/// #977: Mutual settlement offer for a disputed escrow.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SettlementOffer {
    pub proposer: Address,
    pub seller_amount: i128,
    pub created_at: u64,
}

/// #586: A document hash attached to an escrow by a party, with timestamp.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Document {
    pub doc_hash: BytesN<32>,
    pub party: Address,
    pub kind: Symbol,
    pub attached_at: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[contracttype]
pub enum EscrowStatus {
    Active = 0,
    Released = 1,
    Disputed = 2,
    Resolved = 3,
    Refunded = 4,
    PartiallyReleased = 5,
    PartiallyDisputed = 6,
    /// Arbiter has recorded a verdict; funds held pending cooling-off window.
    CoolingOff = 7,
    /// Mutual cancellation requested; awaiting counterparty response (#229).
    CancellationPending = 8,
    /// #237: Escrow created but awaiting seller collateral deposit before becoming Active.
    AwaitingCollateral = 9,
    /// Seller has proposed a role transfer; buyer has a veto window (#244).
    AwaitingBuyerVetoDecision = 10,
    /// #272: Seller marked work complete; awaiting inspector verdict.
    AwaitingInspection = 11,
    /// #272: Inspector approved; buyer may release.
    InspectionPassed = 12,
    /// #272: Inspector rejected; buyer/seller may negotiate or dispute.
    InspectionFailed = 13,
    /// #319: Bounty created but not yet claimed by any solver.
    BountyUnclaimed = 14,
    /// #319: Bounty claimed by a solver; awaiting submission.
    BountyClaimed = 15,
    /// #361: Collateral value dropped below required ratio; release blocked.
    UnderCollateralized = 16,
    /// #797: Buyer abandoned an unfunded escrow; creation bond forfeited to seller.
    Abandoned = 17,
}

/// #799: Aggregate status of a parent escrow and its linked children.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[contracttype]
pub enum ProjectStatus {
    /// No children linked yet, or children still open/in progress.
    InProgress = 0,
    /// Every linked child has been Released or Resolved.
    AllReleased = 1,
    /// At least one child is in a disputed state.
    HasDispute = 2,
    /// Every linked child has been Refunded.
    AllRefunded = 3,
    /// Children are in mixed terminal states (e.g. some released, some refunded).
    Mixed = 4,
    /// At least one child was Abandoned (buyer never funded).
    HasAbandoned = 5,
}

/// Optional feature flags for escrow creation (#797, #799, #800).
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EscrowFeatureOpts {
    /// #800: Accumulated deposits must reach this amount before work is authorized.
    /// `None` => work authorized immediately (legacy behavior).
    pub min_funding_threshold: Option<i128>,
    /// #799: Optional parent escrow this child belongs to.
    pub parent_escrow_id: Option<u32>,
    /// #797: Optional creation bond held separately from principal.
    pub creation_bond: Option<i128>,
    /// #797: Ledgers after creation before an unfunded escrow may be claimed abandoned.
    /// Required when `creation_bond` is set.
    pub funding_deadline_ledgers: Option<u32>,
}

/// Optional inputs to `quote_escrow_costs`. Each field mirrors the input the
/// matching call takes; `None` means the cost is not incurred.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EscrowCostOptions {
    /// Per-escrow arbiter fee override in bps. `None` uses the protocol default.
    pub arbiter_fee_bps: Option<u32>,
    /// Creation bond the buyer would post (#797).
    pub creation_bond: Option<i128>,
    /// Amount the buyer would contribute to the insurance pool.
    pub insurance_contribution: Option<i128>,
}

/// Read-only breakdown of the costs of an escrow, matching what creation,
/// release and dispute verdicts actually charge.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EscrowCostQuote {
    /// Escrowed principal.
    pub amount: i128,
    /// Protocol fee deducted from principal on a dispute verdict.
    pub protocol_fee: i128,
    /// Arbiter fee deducted from principal on a dispute verdict.
    pub arbiter_fee: i128,
    /// Insurance pool contribution, paid via `contribute_to_insurance`.
    pub insurance_contribution: i128,
    /// Creation bond held at creation and refunded on release.
    pub creation_bond: i128,
    /// Total transferred by the buyer up front:
    /// `amount + creation_bond + insurance_contribution`.
    pub total_due_at_creation: i128,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[contracttype]
pub enum DisputeDefaultWinner {
    Buyer = 0,
    Seller = 1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[contracttype]
pub enum CollateralHealthStatus {
    Healthy = 0,
    UnderCollateralized = 1,
}

const ORACLE_COMPARISON_LESS_OR_EQUAL: u32 = 0;
const ORACLE_COMPARISON_GREATER_OR_EQUAL: u32 = 1;

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReleaseCondition {
    pub base: Address,
    pub quote: Address,
    /// 0 = LessOrEqual, 1 = GreaterOrEqual
    pub comparison: u32,
    pub threshold_price: i128,
}

/// Conditional release based on external contract state (#318)
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConditionalRelease {
    pub oracle_contract: Address,
    pub condition_method: Symbol,
    pub expected_value: i128,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PriceData {
    pub price: i128,
    pub timestamp: u64,
}

/// Auto-renewal configuration for recurring service agreements.
/// When provided at escrow creation, the escrow will automatically re-fund
/// and restart at the end of each period for up to `max_renewals` cycles.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AutoRenewConfig {
    /// Maximum number of automatic renewal cycles.
    pub max_renewals: u32,
    /// Duration of each renewal period in ledgers (used to compute new deadline).
    pub renewal_interval_ledgers: u32,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EscrowCreateRequest {
    pub seller: Address,
    pub arbiter: Address,
    pub amount: i128,
    pub token: Address,
    pub deadline: u64,
    pub metadata_hash: Option<BytesN<32>>,
    pub sellers: Vec<(Address, u32)>,
    pub auto_renew: bool,
    pub renewal_count: u32,
    pub buyer_inactivity_secs: u64,
    pub min_lock_until: Option<u64>,
    pub release_base: Option<Address>,
    pub release_quote: Option<Address>,
    pub release_comparison: Option<u32>,
    pub release_threshold_price: Option<i128>,
    pub arbiter_fee_bps: Option<u32>,
    pub dispute_default_winner: Option<u32>, // 0 = Buyer, 1 = Seller
    /// Optional auto-renewal configuration for recurring service agreements.
    pub auto_renew_max_renewals: Option<u32>,
    pub auto_renew_interval_ledgers: Option<u32>,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Escrow {
    pub id: u32,
    pub buyer: Address,
    pub seller: Address,
    pub arbiter: Address,
    pub amount: i128,
    pub original_amount: i128,
    pub token: Address,
    pub status: EscrowStatus,
    pub created_at: u64,
    pub deadline: u64,
    pub metadata_hash: Option<BytesN<32>>,
    pub sellers: Vec<(Address, u32)>, // (address, bps) — multi-party sellers
    pub extensions: EscrowExtensions,
    pub top_up_history: Vec<TopUpEntry>,
    pub top_up_acknowledged: bool,
}

/// Maximum number of distinct token allocations held by a single multi-asset escrow.
const MAX_ASSETS_PER_MULTI_ASSET_ESCROW: u32 = 10;

/// A single (token, amount) allocation within a multi-asset escrow.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AssetAllocation {
    pub token: Address,
    pub amount: i128,
}

/// An escrow that locks several distinct tokens at once under one buyer/seller
/// agreement. All assets move together: a partial release takes the same bps
/// share of every asset in `assets`, and release, refund and dispute resolution
/// settle the remaining balance of every asset together.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MultiAssetEscrow {
    pub id: u32,
    pub buyer: Address,
    pub arbiter: Address,
    pub assets: Vec<AssetAllocation>,
    pub sellers: Vec<(Address, u32)>, // (address, bps) — must sum to 10_000
    pub status: EscrowStatus,
    pub created_at: u64,
    pub deadline: u64,
    pub metadata_hash: Option<BytesN<32>>,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EscrowReceipt {
    pub receipt_id: u32,
    pub escrow_id: u32,
    pub holder: Address,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EscrowExtensions {
    pub auto_renew: bool,
    pub renewal_count: u32,
    pub renewals_remaining: u32,
    pub dispute_timeout_seconds: Option<u64>,
    /// Seconds of buyer inactivity before seller can claim auto-release; 0 = disabled (#150)
    pub buyer_inactivity_secs: u64,
    /// Earliest ledger timestamp when release/partial release is permitted.
    pub min_lock_until: Option<u64>,
    pub release_base: Option<Address>,
    pub release_quote: Option<Address>,
    pub release_comparison: Option<u32>,
    pub release_threshold_price: Option<i128>,
    /// Optional per-escrow arbiter fee override in basis points.
    pub arbiter_fee_bps: Option<u32>,
    /// Optional per-escrow default winner override for dispute timeout (0 = Buyer, 1 = Seller).
    pub dispute_default_winner: Option<u32>,
    /// #237: Required seller collateral as bps of escrow amount (0 = no collateral).
    pub required_collateral_bps: u32,
    /// #237: Forfeiture bps applied to collateral on buyer-favour dispute resolution.
    pub collateral_forfeit_bps: u32,
    /// #237: Ledger timestamp deadline for seller to deposit collateral (0 = not set).
    pub collateral_deposit_deadline: u64,
    /// #237: Actual collateral amount deposited by seller.
    pub collateral_amount: i128,
    /// #241: Optional pre-committed delivery proof hash set by buyer at creation.
    pub delivery_proof_hash: Option<BytesN<32>>,
    /// #272: Optional inspector address for three-party quality gate.
    pub inspector: Option<Address>,
    /// Auto-renewal config (max_renewals + renewal_interval_ledgers); None = no auto-renewal.
    pub auto_renew_max_renewals: Option<u32>,
    pub auto_renew_interval_ledgers: Option<u32>,
    /// Number of renewal cycles completed so far (incremented on each successful renewal).
    pub renewals_completed: u32,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EvidenceSubmission {
    pub evidence_hash: BytesN<32>,
    pub evidence_uri_hash: BytesN<32>,
    pub submitted_at: u64,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Dispute {
    pub escrow_id: u32,
    pub reason: String,
    pub created_at: u64,
    pub resolved: bool,
    pub dispute_amount: i128,
    pub timeout_seconds: Option<u64>,
}

/// #571: Insurance claim details recorded for an escrow.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InsuranceClaimRecord {
    pub claimant: Address,
    pub amount: i128,
    pub claimed_at: u64,
}

// #215: time-locked escrow release data
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TimeLockData {
    pub unlock_at: u64,
    pub beneficiary: Address,
    pub claimed: bool,
}

/// #229: Mutual cancellation request record.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CancellationRequest {
    pub initiator: Address,
    pub reason_hash: BytesN<32>,
    pub requested_at: u64,
    pub expires_at: u64,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeadlineProposal {
    pub proposer: Address,
    pub new_deadline: u64,
    pub proposed_at: u64,
}

/// Active mutual force-majeure hold. While present, the escrow's deadline clock is
/// frozen at `started_at`; ending the hold shifts every frozen deadline forward.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ForceMajeureHold {
    pub started_at: u64,
    /// Hard stop: the hold freezes the clock no further than this timestamp.
    pub max_end: u64,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TopUpEntry {
    pub amount: i128,
    pub timestamp: u64,
    pub cumulative_total: i128,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PartialReleaseRequest {
    pub request_id: u64,
    pub amount: i128,
    pub justification_hash: BytesN<32>,
    pub created_at: u64,
    pub response_deadline: u64,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RevisionRequest {
    pub request_id: u32,
    pub requested_by: Address,
    pub revision_notes_hash: BytesN<32>,
    pub created_at: u64,
    pub response_deadline: u64,
}

/// #1259: Arbiter request for additional evidence from one party of a disputed escrow.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EvidenceRequest {
    pub request_id: u32,
    pub requested_by: Address,
    pub requested_party: Address,
    pub requested_at: u64,
    pub response_deadline: u64,
    pub response_hash: Option<BytesN<32>>,
    pub responded_at: Option<u64>,
    /// Set by `expire_evidence_request` once the deadline passed without a response.
    pub expired: bool,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EscrowTemplateConfig {
    pub arbiter: Address,
    pub token: Address,
    pub deadline_duration: u64, // seconds from escrow creation
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EscrowTemplate {
    pub id: u32,
    pub creator: Address,
    pub config: EscrowTemplateConfig,
    pub active: bool,
}

/// Status of a milestone in a milestone-based escrow (#136).
#[contracttype]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MilestoneStatus {
    Pending = 0,
    Approved = 1,
    Disputed = 2,
}

/// Single milestone in a milestone-based escrow (#136).
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Milestone {
    pub description_hash: BytesN<32>,
    pub amount: i128,
    pub status: MilestoneStatus,
}

const MAX_MILESTONES: u32 = 20;

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EscrowBatchConfig {
    pub seller: Address,
    pub arbiter: Address,
    pub amount: i128,
    pub token: Address,
    pub deadline: u64,
    pub metadata_hash: Option<BytesN<32>>,
    pub sellers: Vec<(Address, u32)>,
    pub auto_renew: bool,
    pub renewal_count: u32,
}

#[derive(Clone)]
#[contracttype]
pub enum DataKey {
    Admin,
    ContractVersion,
    /// Counter for receipt IDs
    EscrowReceiptCounter,
    MigrationCompleted(u32),
    Paused,
    PauseReason,
    EscrowCounter,
    Escrow(u32),
    /// receipt_id -> EscrowReceipt
    EscrowReceipt(u32),
    /// escrow_id -> receipt_id
    EscrowReceiptByEscrow(u32),
    Dispute(u32),
    DeadlineProposal(u32),
    AllowedToken(Address),
    ProtocolFeeBps,
    FeeRecipient,
    TemplateCounter,
    Template(u32),
    ArbiterPool,
    NextArbiterIndex,
    ArbiterNeedsReplacement(u32),
    EscrowMetadata(u32),
    Evidence(u32, Address),
    RenewalAllowance(u32),
    DefaultDisputeTimeout,
    DefaultArbiterFeeBps,
    OracleAddress,
    MaxOracleAge,
    InsurancePool,
    InsuranceToken,
    InsuranceTriggerDays,
    InsuranceAdminConfirmed(u32),
    InsuranceClaimed(u32),
    /// Last timestamp of any buyer action for inactivity tracking (#150)
    LastBuyerAction(u32),
    /// Optional milestone schedule attached to an escrow (#136)
    EscrowMilestones(u32),
    /// Global default winner for dispute timeouts (Buyer or Seller)
    DefaultDisputeWinner,
    /// Timestamp when dispute was raised and arbiter assigned
    DisputeDeadlineStart(u32),
    /// Counter tracking arbiter timeout occurrences per arbiter
    ArbiterTimeoutCount(Address),
    /// Token whitelist contract address
    TokenWhitelistContract,
    /// #215: time-lock metadata per escrow
    TimeLockData(u32),
    /// #229: cancellation request per escrow
    CancellationRequest(u32),
    /// #229: admin-configurable cancellation penalty in basis points
    CancellationPenaltyBps,
    /// #229: admin-configurable cancellation response window in seconds
    CancellationResponseWindow,
    /// #225: max top-up as basis points of original escrow amount (e.g. 5000 = 50%)
    MaxTopUpBps,
    /// #(new): max top-up multiplier (e.g., 3 means max 3x original amount)
    MaxTopupMultiplier,
    /// #(new): partial release response deadline in seconds
    PartialReleaseResponseDeadline,
    /// #(new): pending partial release request per escrow
    PendingPartialRelease(u32),
    /// #(new): partial release request counter per escrow
    PartialReleaseCounter(u32),
    /// #225: cumulative top-up amount per escrow
    EscrowToppedUpAmount(u32),
    /// #237: seller collateral amount locked per escrow
    SellerCollateral(u32),
    /// #241: delivery proof hash submitted by seller (stores proof_hash for event; not the raw proof)
    DeliveryProofSubmitted(u32),
}

/// Overflow storage keys — split from DataKey because #[contracttype] is bounded to 50 variants.
#[derive(Clone)]
#[contracttype]
pub enum DataKey2 {
    /// #244: seller transfer proposal per escrow
    SellerTransferProposal(u32),
    /// #244: admin-configurable veto window in ledgers (default: 100)
    SellerTransferVetoWindow,
    /// #146: (ratee) → (total_score: u64, count: u32) for reputation
    RatingScore(Address),
    /// #146: (escrow_id, rater) → bool — prevents double-rating
    RatingSubmitted(u32, Address),
    /// Cooling-off window seconds after arbiter verdict (0 = disabled)
    ResolutionCoolingOffSeconds,
    /// Pending arbiter verdict awaiting cooling-off
    PendingVerdict(u32),
    /// (escrow_id) → (caller, reason_hash) for dispute resolution flag
    ResolutionFlag(u32),
    /// Amendment proposal for an escrow (escrow_id → AmendmentProposal)
    AmendmentProposal(u32),
    /// Amendment proposal nonce counter per escrow (escrow_id → u32)
    AmendmentNonce(u32),
    /// Admin-configurable amendment proposal expiry window in seconds
    AmendmentExpirySeconds,
    /// #272: Inspector report per escrow
    InspectorReport(u32),
    /// #272: Pending inspector replacement
    InspectorReplacement(u32),
    /// Auto-renewal: ordered list of successor escrow IDs for a given original escrow
    RenewalHistory(u32),
    /// Auto-renewal: number of renewals completed for a given escrow chain (keyed by original ID)
    RenewalsCompleted(u32),
    /// Auto-renewal: whether the buyer has cancelled future renewals for this escrow
    AutoRenewalCancelled(u32),
    /// #317: seller share delegation per escrow (escrow_id, original_seller) → delegate_address
    SellerShareDelegate(u32, Address),
    /// #318: conditional release condition per escrow
    ConditionalReleaseCondition(u32),
    /// #318: buyer waiver signature for conditional release
    BuyerWaiverSigned(u32),
    /// #318: seller waiver signature for conditional release
    SellerWaiverSigned(u32),
    /// #332: BPS-based milestone states for proportional progressive release
    EscrowMilestonesV2(u32),
    /// #420: last timestamp at which the seller raised a veto for this escrow
    SellerVetoLastTimestamp(u32),
    /// #420: admin-configurable veto cooldown in seconds (default: 7 days)
    VetoCooldownSeconds,
    /// #319: Bounty metadata per escrow
    BountyData(u32),
    /// #319: Admin-configurable max rejection rounds for bounties
    MaxBountyRejectionRounds,
    /// #361: min collateral ratio in bps per escrow (escrow_id → u32)
    CollateralMinRatioBps(u32),
    /// #361: oracle address for collateral health checks per escrow
    CollateralOracle(u32),
    /// #577: admin-configurable max batch size for batch escrow creation
    MaxEscrowBatchSize,
    /// #350: ordered list of authorized approver addresses per escrow
    MultiPartyApprovers(u32),
    /// #350: required N-of-M approval threshold per escrow
    MultiPartyThreshold(u32),
    /// #350: set of approver addresses that have already approved release
    ReleaseApprovals(u32),
    /// #353: ordered release schedule (escrow_id → Vec<ReleaseTranche>)
    ReleaseSchedule(u32),
    /// #353: index of the next unclaimed tranche (escrow_id → u32)
    ReleasedIndex(u32),
    /// #366: timestamp (seconds) when the seller raised a veto on fund release
    VetoTimestamp(u32),
    /// #366: admin-configurable window (seconds) before the veto can be overridden (default 48 h)
    VetoOverrideWindow,
    /// #366: immutable reason hash stored by admin when overriding a veto
    VetoReasonHash(u32),
    /// #357: inspector reputation score (inspector → InspectorScore)
    InspectorScore(Address),
    /// #357: minimum inspector accuracy in bps required for high-value escrows (default 0 = disabled)
    MinInspectorScoreBps,
    /// #357: escrow amount above which inspector score threshold is enforced (default 0 = disabled)
    InspectorScoreValueThreshold,
    /// #357: tracks whether the inspector ruling for an escrow has been appealed (escrow_id → bool)
    InspectorRulingAppealed(u32),
    /// #376: ordered milestone schedule for a milestone-gated bounty (escrow_id → Vec<BountyMilestone>)
    BountyMilestones(u32),
    /// #573: paginated bounty submission listing per bounty
    BountySubmissions(u32),
    /// #421: buyer list for a multi-buyer escrow (escrow_id → Vec<Address>)
    MultiBuyerList(u32),
    /// #421: buyer contribution shares (escrow_id → Map<Address, i128>)
    BuyerShares(u32),
    /// #421: buyers that approved release so far (escrow_id → Vec<Address>)
    MultiBuyerReleaseApprovals(u32),
    /// Set to true once add_allowed_token is called; activates internal token allowlist enforcement.
    AllowlistActivated,
    /// #??: Accumulated protocol fees awaiting admin withdrawal, keyed by token address
    AccruedFees(Address),
    /// #574: bounded status transition history per escrow (escrow_id → Vec<(EscrowStatus, u64)>)
    EscrowStatusHistory(u32),
    /// #571: insurance claim details per escrow (escrow_id → InsuranceClaimRecord)
    InsuranceClaimRecord(u32),
    /// #578: running counter of escrows currently in a disputed state (Disputed, PartiallyDisputed, AwaitingBuyerVetoDecision)
    ActiveDisputeCount,
    /// Auto-renewal: maps a renewed (successor) escrow ID back to the original
    /// escrow ID that started its renewal chain, so history can be accumulated
    /// under a single key across multi-hop chains.
    RenewalOriginalId(u32),
}

/// Overflow storage keys beyond DataKey2 (50-variant limit).
#[derive(Clone)]
#[contracttype]
pub enum DataKey3 {
    /// #800: minimum accumulated funding required before work is authorized
    MinFundingThreshold(u32),
    /// #800: whether work has been authorized for this escrow
    WorkAuthorized(u32),
    /// #799: parent escrow id for a child (child_id → parent_id)
    ParentEscrow(u32),
    /// #799: ordered list of child escrow ids for a parent
    ChildEscrows(u32),
    /// #797: creation bond amount held for an escrow
    CreationBond(u32),
    /// #797: absolute ledger sequence after which abandonment may be claimed
    FundingDeadlineLedger(u32),
    /// #797: whether any principal has been deposited
    PrincipalFunded(u32),
    /// Third-party protocol fee sponsorship for an escrow
    FeeSponsorship(u32),
    /// #977: open mutual settlement offer for a disputed escrow
    SettlementOffer(u32),
    /// #586: ordered append-only document history per escrow (escrow_id → Vec<Document>).
    EscrowDocuments(u32),
    /// Revision request feature: pending revision request per escrow
    PendingRevisionRequest(u32),
    /// Revision request feature: revision request counter per escrow
    RevisionRequestCounter(u32),
    /// Revision request feature: maximum allowed revision requests per escrow
    MaxRevisionRequests(u32),
    /// Revision request feature: default response deadline for revision requests (seconds)
    RevisionResponseDeadline,
    /// Keeper reminder: records the request_id for which a MerchantResponseDue
    /// reminder has already been emitted (escrow_id → request_id).
    /// Cleared when the pending request is resolved/removed.
    ReminderSent(u32),
    /// Admin-configurable window (seconds) before `response_deadline` during
    /// which the keeper may emit a MerchantResponseDue reminder.
    /// Default: 3 600 (1 hour).
    ReminderWindowSeconds,
    /// Admin-configurable upper bound on how far (seconds) the buyer may push
    /// the deadline in a single `extend_deadline` call.
    /// Default: 30 * 24 * 60 * 60 (30 days).
    MaxDeadlineExtensionSeconds,
    /// #1067: finalized arbiter ruling (escrow_id → EscrowRuling)
    EscrowRuling(u32),
    /// #1062: set to true once a deadline reminder has been emitted for this escrow
    DeadlineReminderSent(u32),
    /// #1062: admin-configurable deadline reminder window in seconds (default: 48 h)
    DeadlineReminderWindowSeconds,
    /// Admin-configurable reward (bps of escrow.amount) paid to whichever
    /// address calls `auto_release_expired` on an expired escrow.
    /// 0 (default) disables the reward.
    KeeperRewardBps,
    /// Instance: global `ahjoor-pause-registry` consulted by `require_not_paused`.
    PauseRegistry,
    /// Counter for multi-asset escrow IDs (separate namespace from single-asset `Escrow`).
    MultiAssetEscrowCounter,
    /// multi_asset_escrow_id -> MultiAssetEscrow
    MultiAssetEscrow(u32),
    /// #1257: Instance: optional `ahjoor-common` reputation registry for buyer fee discounts.
    ReputationRegistry,
    /// #1257: Instance: reputation fee discount tiers (Vec<RepFeeDiscountTier>).
    RepFeeDiscountTiers,
    /// #1257: protocol fee discount (bps) locked in at escrow creation from the buyer's reputation.
    FeeDiscountBps(u32),
    /// #1255: Instance: max open disputes a single buyer may hold (0 = unlimited, default).
    MaxOpenDisputesPerBuyer,
    /// #1255: Persistent: number of escrows in a dispute state held by a buyer.
    BuyerOpenDisputeCount(Address),
    /// #1254: Instance: per-token protocol fee override (bps). Absent = global fee applies.
    TokenProtocolFeeBps(Address),
    /// Upfront advance: buyer-chosen advance (bps of escrow amount) per escrow
    EscrowAdvanceBps(u32),
    /// Upfront advance: amount already released to the seller on acceptance per escrow
    AdvanceReleased(u32),
    /// Admin-configurable cap on the buyer-chosen advance (bps). Default: 5 000.
    MaxAdvanceBps,
    /// Active mutual force-majeure hold per escrow (escrow_id → ForceMajeureHold)
    ForceMajeureHold(u32),
    /// Admin-configurable cap (seconds) on the length of a single force-majeure hold.
    MaxForceMajeureHoldSeconds,
    /// #1247: Instance: ahjoor-treasury contract that receives protocol fees. Absent = fees accrue for `withdraw_fees`.
    FeeTreasury,
    /// #1248: Instance: DEX router used to swap release payouts into a seller's preferred token.
    SwapRouter,
    /// #1248: Instance: max slippage (bps) tolerated on a release swap. 0 (default) requires no slippage.
    MaxSwapSlippageBps,
    /// #1248: escrow_id -> seller's preferred payout token (absent = pay the escrow token).
    PreferredPayoutToken(u32),
    /// #1259: latest arbiter evidence request per escrow (escrow_id -> EvidenceRequest)
    EvidenceRequest(u32),
    /// #1259: evidence request counter per escrow
    EvidenceRequestCounter(u32),
}

/// #1257: A reputation tier for protocol fee discounts. A buyer whose registry
/// combined score is at least `min_score` (0..=10_000) receives `discount_bps`
/// off the protocol fee. The largest discount among the matching tiers applies.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RepFeeDiscountTier {
    pub min_score: u32,
    pub discount_bps: u32,
}

/// A third party's pre-funded protocol fee for a specific escrow.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FeeSponsorship {
    pub sponsor: Address,
    /// Amount the sponsor transferred into the contract.
    pub amount: i128,
    /// Escrow amount the fee was computed against at sponsorship time.
    pub escrow_amount: i128,
    /// Protocol fee bps in effect at sponsorship time.
    pub fee_bps: u32,
    pub sponsored_at: u64,
    /// True once the sponsorship has been consumed or returned.
    pub settled: bool,
}

/// Arbiter staking bond record for pool arbiters.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ArbiterBond {
    pub arbiter: Address,
    pub bond_amount: i128,
    pub token: Address,
    pub staked_at: u64,
    pub active_escrow_count: u32,
}


/// #357: On-chain reputation record for an inspector.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InspectorScore {
    pub total_rulings: u32,
    pub correct_rulings: u32,
}

/// #353: A single time-locked tranche in a staged release schedule.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReleaseTranche {
    /// Unix timestamp after which this tranche may be claimed.
    pub unlock_at: u64,
    /// Token amount released in this tranche.
    pub amount: i128,
    /// Whether this tranche has already been claimed.
    pub claimed: bool,
}

// ── #332: Milestone BPS Progressive Release ───────────────────────────────────

/// Input type for creating a bps-based milestone escrow.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MilestoneInput {
    pub name: String,
    pub release_bps: u32,
    pub description_hash: BytesN<32>,
    /// #1252: optional delivery deadline (unix seconds). `None` = no deadline.
    pub deadline: Option<u64>,
    /// #1252: bps of this milestone's payout forfeited to the buyer when submitted late.
    pub late_penalty_bps: u32,
}

#[contracttype]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MilestoneStateStatus {
    Pending = 0,
    Submitted = 1,
    Approved = 2,
    Rejected = 3,
}

/// On-chain milestone state for a proportional-release escrow.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MilestoneState {
    pub name: String,
    pub release_bps: u32,
    pub description_hash: BytesN<32>,
    pub status: MilestoneStateStatus,
    pub delivery_hash: Option<BytesN<32>>,
    pub rejection_hash: Option<BytesN<32>>,
    /// #1252: optional delivery deadline (unix seconds). `None` = no deadline.
    pub deadline: Option<u64>,
    /// #1252: bps of the payout forfeited to the buyer if submitted after `deadline`.
    pub late_penalty_bps: u32,
    /// #1252: true when the latest submission landed after `deadline`.
    pub submitted_late: bool,
}

const MAX_PROTOCOL_FEE_BPS: u32 = 200; // 2%
const MAX_ARBITER_FEE_BPS: u32 = 1_000; // 10%
/// Default admin cap on the buyer-chosen upfront advance (50% of escrowed amount).
const DEFAULT_MAX_ADVANCE_BPS: u32 = 5_000;
const DEFAULT_AMENDMENT_EXPIRY_SECONDS: u64 = 7 * 24 * 60 * 60; // 7 days
/// #420: Default veto cooldown — 7 days in seconds.
const DEFAULT_VETO_COOLDOWN_SECONDS: u64 = 7 * 24 * 60 * 60;
const DEFAULT_MAX_BOUNTY_REJECTION_ROUNDS: u32 = 3; // #319: max times a bounty can be rejected and re-opened
const DEFAULT_SELLER_TRANSFER_VETO_WINDOW: u32 = 200; // #244: default buyer veto window in ledgers
const DEFAULT_CANCELLATION_RESPONSE_WINDOW: u64 = 86400; // #229: default 1 day in seconds
/// #366: default admin veto override window — 48 hours
const DEFAULT_VETO_OVERRIDE_WINDOW_SECONDS: u64 = 48 * 60 * 60;
/// #586: maximum number of documents that can be attached to a single escrow.
const MAX_DOCUMENTS_PER_ESCROW: u32 = 50;

// ── #319: Bounty Board for Open Competitive Work Assignment ──────────────────

/// Bounty metadata for open competitive work assignment.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BountySubmission {
    pub solver: Address,
    pub submission_hash: BytesN<32>,
    pub submitted_at: u64,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BountyData {
    /// Hash of the bounty description/requirements.
    pub description_hash: BytesN<32>,
    /// Ledger timestamp deadline for claiming the bounty.
    pub claim_deadline_ledger: u64,
    /// Ledger timestamp deadline for submitting work after claiming.
    pub submission_deadline_ledger: u64,
    /// Address of the solver who claimed the bounty (None if unclaimed).
    pub solver: Option<Address>,
    /// Hash of the submitted work (None if not yet submitted).
    pub submission_hash: Option<BytesN<32>>,
    /// Number of times this bounty has been rejected and re-opened.
    pub rejection_count: u32,
    /// Bounty funds already paid out before final cancellation.
    pub fees_disbursed: i128,
}

// ── #376: Bounty Board Milestone Gating with Verifier Sign-Off Chain ─────────

/// #376: Verification status of a single milestone in a milestone-gated bounty.
#[contracttype]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BountyMilestoneStatus {
    /// Awaiting deliverable submission from the solver.
    Pending = 0,
    /// Deliverable submitted; awaiting the designated verifier's sign-off.
    Submitted = 1,
    /// Verifier signed off; tranche transfer in progress.
    Verified = 2,
    /// Tranche has been released to the solver.
    Paid = 3,
}

/// #376: Input describing one milestone when creating a milestone-gated bounty.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BountyMilestoneInput {
    /// Hash of the sub-deliverable description/requirements.
    pub description_hash: BytesN<32>,
    /// Address authorized to verify (sign off) this milestone.
    pub verifier: Address,
    /// Token amount released to the solver when this milestone is verified.
    pub amount: i128,
}

/// #376: On-chain state for a single milestone of a milestone-gated bounty.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BountyMilestone {
    /// Hash of the sub-deliverable description/requirements.
    pub description_hash: BytesN<32>,
    /// Address authorized to verify (sign off) this milestone.
    pub verifier: Address,
    /// Token amount released to the solver when this milestone is verified.
    pub amount: i128,
    /// Current verification status of this milestone.
    pub status: BountyMilestoneStatus,
    /// Hash of the deliverable submitted by the solver (None until submitted).
    pub deliverable_hash: Option<BytesN<32>>,
}

/// #244: Pending seller role transfer proposal.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SellerTransferProposal {
    pub original_seller: Address,
    pub new_seller: Address,
    pub veto_deadline: u32, // ledger sequence
}

/// Mutual amendment proposal for post-creation term changes.
/// Both buyer and seller must sign the same proposal for it to take effect.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AmendmentProposal {
    /// Incrementing nonce so each proposal is unique even if terms repeat.
    pub nonce: u32,
    /// Proposer address (buyer or seller).
    pub proposer: Address,
    /// New escrow amount, or None to keep current.
    pub new_amount: Option<i128>,
    /// New deadline (unix timestamp), or None to keep current.
    pub new_deadline: Option<u64>,
    /// New metadata hash, or None to keep current.
    pub new_metadata_hash: Option<BytesN<32>>,
    /// Ledger timestamp when this proposal was created.
    pub proposed_at: u64,
    /// Ledger timestamp after which this proposal expires.
    pub expires_at: u64,
    /// Whether the buyer has signed this proposal.
    pub buyer_signed: bool,
    /// Whether the seller has signed this proposal.
    pub seller_signed: bool,
}

/// #272: Inspector report stored on-chain.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InspectorReport {
    pub inspector: Address,
    pub approved: bool,
    pub report_hash: BytesN<32>,
    pub submitted_at: u64,
}

/// #272: Pending inspector replacement request.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InspectorReplacement {
    pub new_inspector: Address,
    pub buyer_signed: bool,
    pub seller_signed: bool,
}

/// Verdict recorded by arbiter during cooling-off period.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingVerdict {
    pub buyer_percent: u32,
    pub arbiter: Address,
    pub recorded_at: u64,
    /// #1067: IPFS/SHA-256 hash of the off-chain rationale document.
    pub rationale_hash: BytesN<32>,
}

/// #1067: Stored ruling record returned by `get_ruling`.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EscrowRuling {
    pub buyer_percent: u32,
    pub arbiter: Address,
    pub rationale_hash: BytesN<32>,
    pub recorded_at: u64,
}

/// #1097: Deployment manifest returned by `get_manifest`.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EscrowManifest {
    pub version: u32,
    pub admin: Option<Address>,
    pub paused: bool,
    pub token_whitelist_contract: Option<Address>,
    pub oracle_contract: Option<Address>,
    pub insurance_token: Option<Address>,
}

/// Aggregate view returned by `get_escrow_details`. Optional sub-records are
/// `None` when the feature is absent for this escrow.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EscrowDetails {
    pub escrow: Escrow,
    pub status_history: Vec<(EscrowStatus, u64)>,
    pub dispute: Option<Dispute>,
    pub milestones: Option<Vec<Milestone>>,
    pub inspector_report: Option<InspectorReport>,
    pub release_schedule: Option<Vec<ReleaseTranche>>,
    pub settlement_offer: Option<SettlementOffer>,
}

mod oracle {
    use crate::PriceData;
    use soroban_sdk::{contractclient, Address, Env};

    #[allow(dead_code)]
    #[contractclient(name = "OracleClient")]
    pub trait OracleInterface {
        fn lastprice(env: Env, base: Address, quote: Address) -> Option<PriceData>;
    }
}

/// #1248: DEX router. `swap` pulls `input_amount` of `input_token` from `from`
/// (using the allowance granted to the router), reverts if the output would be
/// below `min_output`, and sends the output to `recipient`.
mod swap_router {
    use soroban_sdk::{contractclient, Address, Env};

    #[allow(dead_code)]
    #[contractclient(name = "SwapRouterClient")]
    pub trait SwapRouterInterface {
        fn swap(
            env: Env,
            from: Address,
            input_token: Address,
            output_token: Address,
            input_amount: i128,
            min_output: i128,
            recipient: Address,
        ) -> i128;
    }
}

mod events;
mod reputation;

#[contract]
pub struct AhjoorEscrowContract;

impl AhjoorEscrowContract {
    /// Persist an escrow record and bump its TTL.
    fn save_escrow(env: &Env, escrow_id: u32, escrow: &Escrow) {
        env.storage()
            .persistent()
            .set(&DataKey::Escrow(escrow_id), escrow);
        env.storage().persistent().extend_ttl(
            &DataKey::Escrow(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
    }
}

#[contractimpl]
impl AhjoorEscrowContract {
    /// Initialize upgrade admin and contract versioning state.
    pub fn initialize(env: Env, admin: Address) {
        if env.storage().instance().has(&DataKey::Admin) {
            panic_with_error!(&env, EscrowError::AlreadyInitialized);
        }

        env.storage().instance().set(&DataKey::Admin, &admin);
        env.storage()
            .instance()
            .set(&DataKey::ContractVersion, &1u32);
        env.storage()
            .instance()
            .set(&DataKey::DefaultDisputeTimeout, &DEFAULT_DISPUTE_TIMEOUT_SECONDS);
        env.storage().instance().set(&DataKey::DefaultArbiterFeeBps, &0u32);
        env.storage().instance().set(&DataKey::InsurancePool, &0i128);
        env.storage()
            .instance()
            .set(&DataKey::InsuranceTriggerDays, &DEFAULT_INSURANCE_TRIGGER_DAYS);
        env.storage()
            .instance()
            .set(&DataKey::MaxOracleAge, &DEFAULT_MAX_ORACLE_AGE_SECONDS);
        env.storage()
            .instance()
            .set(&DataKey::DefaultDisputeWinner, &DisputeDefaultWinner::Buyer);
        env.storage().instance().set(&DataKey::MaxTopupMultiplier, &DEFAULT_MAX_TOPUP_MULTIPLIER);
        env.storage().instance().set(&DataKey::PartialReleaseResponseDeadline, &DEFAULT_PARTIAL_RELEASE_RESPONSE_DEADLINE);
        env.storage().instance().set(&DataKey2::MaxBountyRejectionRounds, &DEFAULT_MAX_BOUNTY_REJECTION_ROUNDS);
        env.storage().instance().set(&DataKey2::MaxEscrowBatchSize, &DEFAULT_MAX_BATCH_ESCROWS);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Create a new escrow. Funds are transferred from buyer to contract.
    /// Returns the escrow ID.
    pub fn create_escrow(
        env: Env,
        buyer: Address,
        seller: Address,
        arbiter: Address,
        amount: i128,
        token: Address,
        deadline: u64,
        metadata_hash: Option<BytesN<32>>,
        sellers: Vec<(Address, u32)>,
        auto_renew: bool,
        renewal_count: u32,
    ) -> u32 {
        Self::require_not_paused(&env);
        buyer.require_auth();

        let request = EscrowCreateRequest {
            seller,
            arbiter,
            amount,
            token,
            deadline,
            metadata_hash,
            sellers,
            auto_renew,
            renewal_count,
            buyer_inactivity_secs: 0,
            min_lock_until: None,
            release_base: None,
            release_quote: None,
            release_comparison: None,
            release_threshold_price: None,
            arbiter_fee_bps: None,
            dispute_default_winner: None,
            auto_renew_max_renewals: None,

            auto_renew_interval_ledgers: None,
        };

        Self::create_escrow_core(&env, &buyer, request)
    }

    /// #1256: Create a new escrow, but only if the seller's average rating meets
    /// `min_seller_rating` (1-5). Unrated sellers pass only when `allow_unrated_sellers` is true.
    /// `None` disables the check and behaves like `create_escrow`.
    pub fn create_escrow_with_min_rating(
        env: Env,
        buyer: Address,
        seller: Address,
        arbiter: Address,
        amount: i128,
        token: Address,
        deadline: u64,
        metadata_hash: Option<BytesN<32>>,
        sellers: Vec<(Address, u32)>,
        min_seller_rating: Option<u32>,
        allow_unrated_sellers: bool,
    ) -> u32 {
        Self::require_not_paused(&env);
        buyer.require_auth();

        if let Some(min_rating) = min_seller_rating {
            if min_rating < 1 || min_rating > 5 {
                panic_with_error!(&env, EscrowErrorExt4::RatingMustBeBetween1And5);
            }
            let (avg_x100, count) = Self::get_party_rating(env.clone(), seller.clone());
            if count == 0 {
                if !allow_unrated_sellers {
                    panic_with_error!(&env, EscrowErrorExt7::UnratedSellerNotAllowed);
                }
            } else if avg_x100 < min_rating * 100 {
                panic_with_error!(&env, EscrowErrorExt7::SellerRatingBelowMinimum);
            }
        }

        let request = EscrowCreateRequest {
            seller,
            arbiter,
            amount,
            token,
            deadline,
            metadata_hash,
            sellers,
            auto_renew: false,
            renewal_count: 0,
            buyer_inactivity_secs: 0,
            min_lock_until: None,
            release_base: None,
            release_quote: None,
            release_comparison: None,
            release_threshold_price: None,
            arbiter_fee_bps: None,
            dispute_default_winner: None,
            auto_renew_max_renewals: None,
            auto_renew_interval_ledgers: None,
        };

        Self::create_escrow_core(&env, &buyer, request)
    }

    /// Create a new escrow with explicit inactivity release configuration.
    pub fn create_escrow_with_inactivity(
        env: Env,
        buyer: Address,
        seller: Address,
        arbiter: Address,
        amount: i128,
        token: Address,
        deadline: u64,
        metadata_hash: Option<BytesN<32>>,
        sellers: Vec<(Address, u32)>,
        renewal_count: u32,
        buyer_inactivity_secs: u64,
    ) -> u32 {
        Self::require_not_paused(&env);
        buyer.require_auth();

        let auto_renew = renewal_count > 0;

        let request = EscrowCreateRequest {
            seller,
            arbiter,
            amount,
            token,
            deadline,
            metadata_hash,
            sellers,
            auto_renew,
            renewal_count,
            buyer_inactivity_secs,
            min_lock_until: None,
            release_base: None,
            release_quote: None,
            release_comparison: None,
            release_threshold_price: None,
            arbiter_fee_bps: None,
            dispute_default_winner: None,
            auto_renew_max_renewals: None,

            auto_renew_interval_ledgers: None,
        };

        Self::create_escrow_core(&env, &buyer, request)
    }

    /// Create a new escrow with optional lock, oracle condition, and per-escrow arbiter fee.
    pub fn create_escrow_v2(env: Env, buyer: Address, request: EscrowCreateRequest) -> u32 {
        Self::require_not_paused(&env);
        buyer.require_auth();

        Self::create_escrow_core(&env, &buyer, request)
    }

    /// Create an escrow with optional funding threshold, parent link, and/or creation bond
    /// (#797, #799, #800).
    pub fn create_escrow_with_features(
        env: Env,
        buyer: Address,
        seller: Address,
        arbiter: Address,
        amount: i128,
        token: Address,
        deadline: u64,
        metadata_hash: Option<BytesN<32>>,
        features: EscrowFeatureOpts,
    ) -> u32 {
        Self::require_not_paused(&env);
        buyer.require_auth();

        let request = EscrowCreateRequest {
            seller,
            arbiter,
            amount,
            token,
            deadline,
            metadata_hash,
            sellers: Vec::new(&env),
            auto_renew: false,
            renewal_count: 0,
            buyer_inactivity_secs: 0,
            min_lock_until: None,
            release_base: None,
            release_quote: None,
            release_comparison: None,
            release_threshold_price: None,
            arbiter_fee_bps: None,
            dispute_default_winner: None,
            auto_renew_max_renewals: None,
            auto_renew_interval_ledgers: None,
        };

        Self::create_escrow_core_with_features(&env, &buyer, request, features)
    }

    /// Create a new escrow with an AutoRenewConfig for recurring service agreements.
    /// Funds are transferred from buyer to contract immediately.
    /// Returns the escrow ID.
    pub fn create_escrow_with_auto_renew(
        env: Env,
        buyer: Address,
        seller: Address,
        arbiter: Address,
        amount: i128,
        token: Address,
        deadline: u64,
        metadata_hash: Option<BytesN<32>>,
        auto_renew_config: AutoRenewConfig,
    ) -> u32 {
        Self::require_not_paused(&env);
        buyer.require_auth();

        let request = EscrowCreateRequest {
            seller,
            arbiter,
            amount,
            token,
            deadline,
            metadata_hash,
            sellers: Vec::new(&env),
            auto_renew: true,
            renewal_count: auto_renew_config.max_renewals,
            buyer_inactivity_secs: 0,
            min_lock_until: None,
            release_base: None,
            release_quote: None,
            release_comparison: None,
            release_threshold_price: None,
            arbiter_fee_bps: None,
            dispute_default_winner: None,
            auto_renew_max_renewals: Some(auto_renew_config.max_renewals),
            auto_renew_interval_ledgers: Some(auto_renew_config.renewal_interval_ledgers),
        };

        Self::create_escrow_core(&env, &buyer, request)
    }

    /// Create a multi-buyer escrow where each buyer funds a fixed share.
    /// Buyers pre-approve allowances to this contract and are pulled via transfer_from.
    pub fn create_multi_buyer_escrow(
        env: Env,
        buyers: Vec<(Address, i128)>,
        seller: Address,
        arbiter: Address,
        token: Address,
        deadline: u64,
    ) -> u32 {
        Self::require_not_paused(&env);
        Self::require_token_allowed(&env, &token);

        if buyers.is_empty() {
            panic_with_error!(&env, EscrowError::AtLeastOneBuyerIsRequired);
        }
        if deadline <= env.ledger().timestamp() {
            panic_with_error!(&env, EscrowError::DeadlineMustBeFuture);
        }

        let token_client = token::Client::new(&env, &token);
        let mut seen: Vec<Address> = Vec::new(&env);
        let mut buyer_list: Vec<Address> = Vec::new(&env);
        let mut buyer_shares: Map<Address, i128> = Map::new(&env);
        let mut total_amount: i128 = 0;

        for i in 0..buyers.len() {
            let (buyer, amount) = buyers.get(i).unwrap();
            if amount <= 0 {
                panic_with_error!(&env, EscrowError::BuyerContributionMustBePositive);
            }
            if seen.contains(&buyer) {
                panic_with_error!(&env, EscrowError::DuplicateBuyerInList);
            }
            seen.push_back(buyer.clone());
            buyer_list.push_back(buyer.clone());
            buyer_shares.set(buyer.clone(), amount);
            total_amount = total_amount
                .checked_add(amount)
                .expect("Total amount overflow");

            token_client.transfer_from(
                &env.current_contract_address(),
                &buyer,
                &env.current_contract_address(),
                &amount,
            );
        }

        let escrow_id = Self::next_escrow_id(&env);
        let primary_buyer = buyer_list.get(0).unwrap();
        let now = env.ledger().timestamp();

        let mut sellers: Vec<(Address, u32)> = Vec::new(&env);
        sellers.push_back((seller.clone(), 10_000));

        Self::record_status_history(&env, escrow_id, EscrowStatus::Active);
        let escrow = Escrow {
            id: escrow_id,
            buyer: primary_buyer.clone(),
            seller: seller.clone(),
            arbiter: arbiter.clone(),
            amount: total_amount,
            original_amount: total_amount,
            token: token.clone(),
            status: EscrowStatus::Active,
            created_at: now,
            deadline,
            metadata_hash: None,
            sellers,
            extensions: EscrowExtensions {
                auto_renew: false,
                renewal_count: 0,
                renewals_remaining: 0,
                dispute_timeout_seconds: None,
                buyer_inactivity_secs: 0,
                min_lock_until: None,
                release_base: None,
                release_quote: None,
                release_comparison: None,
                release_threshold_price: None,
                arbiter_fee_bps: None,
                dispute_default_winner: None,
                required_collateral_bps: 0,
                collateral_forfeit_bps: 0,
                collateral_deposit_deadline: 0,
                collateral_amount: 0,
                delivery_proof_hash: None,
                inspector: None,
                auto_renew_max_renewals: None,
                auto_renew_interval_ledgers: None,
                renewals_completed: 0,
            },
            top_up_history: Vec::new(&env),
            top_up_acknowledged: true,
        };

        Self::save_escrow(&env, escrow_id, &escrow);

        env.storage()
            .persistent()
            .set(&DataKey2::MultiBuyerList(escrow_id), &buyer_list);
        env.storage().persistent().extend_ttl(
            &DataKey2::MultiBuyerList(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        env.storage()
            .persistent()
            .set(&DataKey2::BuyerShares(escrow_id), &buyer_shares);
        env.storage().persistent().extend_ttl(
            &DataKey2::BuyerShares(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        env.storage()
            .persistent()
            .set(&DataKey2::MultiBuyerReleaseApprovals(escrow_id), &Vec::<Address>::new(&env));
        env.storage().persistent().extend_ttl(
            &DataKey2::MultiBuyerReleaseApprovals(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        // Mint EscrowReceipt assigned to seller for consistency with single-buyer flow.
        let receipt_id = Self::next_receipt_id(&env);
        let receipt = EscrowReceipt {
            receipt_id,
            escrow_id,
            holder: seller.clone(),
        };
        env.storage()
            .persistent()
            .set(&DataKey::EscrowReceipt(receipt_id), &receipt);
        env.storage()
            .persistent()
            .set(&DataKey::EscrowReceiptByEscrow(escrow_id), &receipt_id);
        env.storage().persistent().extend_ttl(
            &DataKey::EscrowReceipt(receipt_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        events::emit_escrow_receipt_minted(&env, receipt_id, escrow_id, seller.clone());

        events::emit_escrow_created(
            &env,
            escrow_id,
            primary_buyer,
            seller.clone(),
            arbiter,
            total_amount,
            token,
            deadline,
        );
        events::emit_multi_party_escrow_created(&env, escrow_id, buyers.len(), total_amount);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        escrow_id
    }

    /// Create up to 10 escrows in one atomic transaction.
    /// Returns the list of contiguous escrow IDs created.
    pub fn create_escrows_batch(
        env: Env,
        buyer: Address,
        escrow_configs: Vec<EscrowBatchConfig>,
    ) -> Vec<u32> {
        Self::require_not_paused(&env);
        buyer.require_auth();

        if escrow_configs.is_empty() {
            panic_with_error!(&env, EscrowError::BatchMustContainAtLeastOneEscrowConfig);
        }
        let max_batch_size: u32 = env.storage().instance().get(&DataKey2::MaxEscrowBatchSize).unwrap_or(DEFAULT_MAX_BATCH_ESCROWS);
        if escrow_configs.len() > max_batch_size {
            panic_with_error!(&env, EscrowError::BatchSizeExceedsMaximum10Escrows);
        }

        let mut created_ids: Vec<u32> = Vec::new(&env);
        let mut first_id: Option<u32> = None;
        let mut last_id: u32 = 0;

        for i in 0..escrow_configs.len() {
            let cfg = escrow_configs.get(i).unwrap();
            let escrow_id = Self::create_escrow_core(
                &env,
                &buyer,
                EscrowCreateRequest {
                    seller: cfg.seller,
                    arbiter: cfg.arbiter,
                    amount: cfg.amount,
                    token: cfg.token,
                    deadline: cfg.deadline,
                    metadata_hash: cfg.metadata_hash,
                    sellers: cfg.sellers,
                    auto_renew: cfg.auto_renew,
                    renewal_count: cfg.renewal_count,
                    buyer_inactivity_secs: 0,
                    min_lock_until: None,
                    release_base: None,
                    release_quote: None,
                    release_comparison: None,
                    release_threshold_price: None,
                    arbiter_fee_bps: None,
                    dispute_default_winner: None,
                    auto_renew_max_renewals: None,

                    auto_renew_interval_ledgers: None,
                },
            );

            if first_id.is_none() {
                first_id = Some(escrow_id);
            }
            last_id = escrow_id;
            created_ids.push_back(escrow_id);
        }

        events::emit_batch_escrow_created(
            &env,
            escrow_configs.len(),
            first_id.expect("Batch contained no escrows"),
            last_id,
        );

        created_ids
    }

    // ─── #272: Escrow Third-Party Inspector Role ─────────────────────────────

    /// Create an escrow with an optional inspector for quality gate.
    pub fn create_escrow_with_inspector(
        env: Env,
        buyer: Address,
        request: EscrowCreateRequest,
        inspector: Option<Address>,
    ) -> u32 {
        Self::require_not_paused(&env);
        buyer.require_auth();
        if let Some(ref insp) = inspector {
            // An inspector who is also a party to the escrow has a conflict of
            // interest and cannot provide an independent quality verdict.
            if *insp == buyer || *insp == request.seller {
                panic_with_error!(&env, EscrowErrorExt5::InspectorCannotBeBuyerOrSeller);
            }
            // #357: Enforce inspector score threshold for high-value escrows
            Self::require_inspector_score_ok(&env, insp, request.amount);
        }
        let escrow_id = Self::create_escrow_core(&env, &buyer, request);
        if let Some(ref insp) = inspector {
            let mut escrow: Escrow = env
                .storage().persistent().get(&DataKey::Escrow(escrow_id)).expect("Escrow not found");
            escrow.extensions.inspector = Some(insp.clone());
            Self::save_escrow(&env, escrow_id, &escrow);
        }
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        escrow_id
    }

    /// Seller marks work complete. If inspector is set, moves to AwaitingInspection.
    pub fn seller_mark_complete(env: Env, seller: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        seller.require_auth();
        let mut escrow: Escrow = env
            .storage().persistent().get(&DataKey::Escrow(escrow_id)).expect("Escrow not found");
        if escrow.seller != seller { panic_with_error!(&env, EscrowError::OnlySellerCanMarkComplete); }

        if escrow.extensions.inspector.is_none() {
            // No inspector configured — nothing to gate; buyer can release directly.
            if !Self::is_open_escrow_status(escrow.status) { panic_with_error!(&env, EscrowError::EscrowIsNotActive); }
            return;
        }

        // Allow resubmission after a prior inspection failure, in addition to the
        // normal open statuses.
        if !Self::is_open_escrow_status(escrow.status) && escrow.status != EscrowStatus::InspectionFailed {
            panic_with_error!(&env, EscrowError::EscrowIsNotActive);
        }
        escrow.status = EscrowStatus::AwaitingInspection;
        Self::record_status_history(&env, escrow_id, EscrowStatus::AwaitingInspection);
        Self::save_escrow(&env, escrow_id, &escrow);
        events::emit_seller_marked_complete(&env, escrow_id, seller);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Inspector submits their verdict. Moves status to InspectionPassed or InspectionFailed.
    pub fn submit_inspection_report(
        env: Env,
        inspector: Address,
        escrow_id: u32,
        approved: bool,
        report_hash: BytesN<32>,
    ) {
        Self::require_not_paused(&env);
        inspector.require_auth();
        let mut escrow: Escrow = env
            .storage().persistent().get(&DataKey::Escrow(escrow_id)).expect("Escrow not found");
        if escrow.status != EscrowStatus::AwaitingInspection {
            panic_with_error!(&env, EscrowError::EscrowIsNotAwaitingInspection);
        }
        let stored_inspector = escrow.extensions.inspector.clone().expect("No inspector set");
        if inspector != stored_inspector { panic_with_error!(&env, EscrowError::OnlyAssignedInspectorCanSubmitReport); }
        let report = InspectorReport {
            inspector: inspector.clone(),
            approved,
            report_hash: report_hash.clone(),
            submitted_at: env.ledger().timestamp(),
        };
        env.storage().persistent().set(&DataKey2::InspectorReport(escrow_id), &report);
        env.storage().persistent().extend_ttl(
            &DataKey2::InspectorReport(escrow_id), PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT,
        );
        escrow.status = if approved { EscrowStatus::InspectionPassed } else { EscrowStatus::InspectionFailed };
        Self::save_escrow(&env, escrow_id, &escrow);
        events::emit_inspection_report_submitted(&env, escrow_id, inspector, approved, report_hash);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Replace inspector by mutual agreement (both buyer and seller must call).
    pub fn replace_inspector(env: Env, caller: Address, escrow_id: u32, new_inspector: Address) {
        Self::require_not_paused(&env);
        caller.require_auth();
        let escrow: Escrow = env
            .storage().persistent().get(&DataKey::Escrow(escrow_id)).expect("Escrow not found");
        if caller != escrow.buyer && caller != escrow.seller {
            panic_with_error!(&env, EscrowError::OnlyBuyerOrSellerCanProposeInspectorReplacement);
        }
        if escrow.extensions.inspector.is_none() { panic_with_error!(&env, EscrowError::NoInspectorSetEscrow); }
        let key = DataKey2::InspectorReplacement(escrow_id);
        let mut replacement: InspectorReplacement = env
            .storage().persistent().get(&key)
            .unwrap_or(InspectorReplacement {
                new_inspector: new_inspector.clone(),
                buyer_signed: false,
                seller_signed: false,
            });
        if replacement.new_inspector != new_inspector {
            replacement = InspectorReplacement { new_inspector: new_inspector.clone(), buyer_signed: false, seller_signed: false };
        }
        if caller == escrow.buyer { replacement.buyer_signed = true; } else { replacement.seller_signed = true; }
        if replacement.buyer_signed && replacement.seller_signed {
            let mut updated = escrow.clone();
            let old_inspector = updated.extensions.inspector.clone().unwrap();
            updated.extensions.inspector = Some(new_inspector.clone());
            if updated.status == EscrowStatus::AwaitingInspection || updated.status == EscrowStatus::InspectionFailed {
                updated.status = EscrowStatus::Active;
                Self::record_status_history(&env, escrow_id, EscrowStatus::Active);
            }
            Self::save_escrow(&env, escrow_id, &updated);
            env.storage().persistent().remove(&key);
            Self::record_inspector_incomplete_ruling(&env, &old_inspector);
            events::emit_inspector_replaced(&env, escrow_id, old_inspector, new_inspector);
        } else {
            env.storage().persistent().set(&key, &replacement);
            env.storage().persistent().extend_ttl(
                &key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT,
            );
        }
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Get the inspector report for an escrow.
    pub fn get_inspector_report(env: Env, escrow_id: u32) -> Option<InspectorReport> {
        env.storage().persistent().get(&DataKey2::InspectorReport(escrow_id))
    }

    // ─── #357: Inspector Reputation Scoring ─────────────────────────────────

    /// Admin-configurable minimum inspector accuracy (bps) and value threshold.
    /// Inspectors below min_score_bps are blocked from escrows above value_threshold.
    /// Set value_threshold to 0 to disable gating entirely.
    pub fn set_inspector_score_threshold(
        env: Env,
        admin: Address,
        min_score_bps: u32,
        value_threshold: i128,
    ) {
        admin.require_auth();
        let stored_admin: Address = env
            .storage().instance().get(&DataKey::Admin).expect("Not initialized");
        if admin != stored_admin { panic_with_error!(&env, EscrowError::OnlyAdminCanSetInspectorScoreThreshold); }
        if min_score_bps > 10_000 { panic_with_error!(&env, EscrowError::MinScoreBpsExceedsMaximum); }
        env.storage().instance().set(&DataKey2::MinInspectorScoreBps, &min_score_bps);
        env.storage().instance().set(&DataKey2::InspectorScoreValueThreshold, &value_threshold);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Returns the inspector's on-chain reputation score.
    /// Returns (total_rulings, correct_rulings, accuracy_bps).
    /// New inspectors with no rulings return (0, 0, 10_000) — neutral/full trust.
    pub fn get_inspector_score(env: Env, inspector: Address) -> (u32, u32, u32) {
        let score: InspectorScore = env
            .storage()
            .persistent()
            .get(&DataKey2::InspectorScore(inspector))
            .unwrap_or(InspectorScore { total_rulings: 0, correct_rulings: 0 });
        let accuracy_bps = if score.total_rulings == 0 {
            10_000
        } else {
            (score.correct_rulings as u32 * 10_000) / score.total_rulings
        };
        (score.total_rulings, score.correct_rulings, accuracy_bps)
    }

    /// Admin-only: reverse a previous inspector ruling (e.g. overturned on appeal).
    /// Decrements the inspector's correct_rulings and emits InspectorScoreUpdated.
    /// Panics if the ruling was already appealed or no inspector was on the escrow.
    pub fn appeal_inspector_ruling(env: Env, admin: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        admin.require_auth();
        let stored_admin: Address = env
            .storage().instance().get(&DataKey::Admin).expect("Not initialized");
        if admin != stored_admin { panic_with_error!(&env, EscrowError::OnlyAdminCanAppealInspectorRuling); }

        // Ensure an inspector was involved
        let escrow: Escrow = env
            .storage().persistent().get(&DataKey::Escrow(escrow_id)).expect("Escrow not found");
        let inspector = escrow.extensions.inspector.clone().expect("No inspector on this escrow");

        // Prevent double-appeal
        let already_appealed: bool = env
            .storage()
            .persistent()
            .get(&DataKey2::InspectorRulingAppealed(escrow_id))
            .unwrap_or(false);
        if already_appealed { panic_with_error!(&env, EscrowError::InspectorRulingAlreadyAppealedEscrow); }

        // Decrement correct_rulings (floor at 0)
        let key = DataKey2::InspectorScore(inspector.clone());
        let mut score: InspectorScore = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or(InspectorScore { total_rulings: 1, correct_rulings: 1 });
        if score.correct_rulings > 0 {
            score.correct_rulings -= 1;
        }
        env.storage().persistent().set(&key, &score);
        env.storage().persistent().extend_ttl(&key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);

        // Mark as appealed
        env.storage().persistent().set(&DataKey2::InspectorRulingAppealed(escrow_id), &true);
        env.storage().persistent().extend_ttl(
            &DataKey2::InspectorRulingAppealed(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT,
        );

        let accuracy_bps = if score.total_rulings == 0 {
            10_000
        } else {
            (score.correct_rulings * 10_000) / score.total_rulings
        };
        events::emit_inspector_score_updated(&env, inspector, score.total_rulings, score.correct_rulings, accuracy_bps);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Returns whether the inspector ruling for this escrow has already been appealed.
    pub fn get_inspector_ruling_appealed(env: Env, escrow_id: u32) -> bool {
        env.storage()
            .persistent()
            .get(&DataKey2::InspectorRulingAppealed(escrow_id))
            .unwrap_or(false)
    }

    /// Internal: record a ruling for an inspector (increment total + correct).
    /// Initializes to (1, 1) on first ruling for a neutral starting score.
    fn record_inspector_ruling(env: &Env, inspector: &Address, correct: bool) {
        let key = DataKey2::InspectorScore(inspector.clone());
        let mut score: InspectorScore = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or(InspectorScore { total_rulings: 0, correct_rulings: 0 });

        if score.total_rulings == 0 {
            // First ruling: initialize to neutral (1 total, 1 correct)
            score.total_rulings = 1;
            score.correct_rulings = 1;
        } else {
            score.total_rulings = score.total_rulings.saturating_add(1);
            if correct {
                score.correct_rulings = score.correct_rulings.saturating_add(1);
            }
        }

        env.storage().persistent().set(&key, &score);
        env.storage().persistent().extend_ttl(&key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);

        let accuracy_bps = (score.correct_rulings * 10_000) / score.total_rulings;
        events::emit_inspector_score_updated(env, inspector.clone(), score.total_rulings, score.correct_rulings, accuracy_bps);
    }

    /// Internal: replacement before a ruling counts as an incomplete ruling.
    fn record_inspector_incomplete_ruling(env: &Env, inspector: &Address) {
        let key = DataKey2::InspectorScore(inspector.clone());
        let mut score: InspectorScore = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or(InspectorScore { total_rulings: 0, correct_rulings: 0 });

        score.total_rulings = score.total_rulings.saturating_add(1);

        env.storage().persistent().set(&key, &score);
        env.storage().persistent().extend_ttl(&key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);

        let accuracy_bps = if score.total_rulings == 0 {
            10_000
        } else {
            (score.correct_rulings * 10_000) / score.total_rulings
        };
        events::emit_inspector_score_updated(env, inspector.clone(), score.total_rulings, score.correct_rulings, accuracy_bps);
    }

    /// Internal: check that the inspector meets the score threshold for a high-value escrow.
    fn require_inspector_score_ok(env: &Env, inspector: &Address, amount: i128) {
        let value_threshold: i128 = env
            .storage().instance().get(&DataKey2::InspectorScoreValueThreshold).unwrap_or(0);
        if value_threshold == 0 || amount <= value_threshold { return; }

        let min_score_bps: u32 = env
            .storage().instance().get(&DataKey2::MinInspectorScoreBps).unwrap_or(0);
        if min_score_bps == 0 { return; }

        let score: InspectorScore = env
            .storage()
            .persistent()
            .get(&DataKey2::InspectorScore(inspector.clone()))
            .unwrap_or(InspectorScore { total_rulings: 0, correct_rulings: 0 });

        // New inspectors (0 rulings) pass — they have not been disqualified yet
        if score.total_rulings == 0 { return; }

        let accuracy_bps = (score.correct_rulings * 10_000) / score.total_rulings;
        if accuracy_bps < min_score_bps {
            panic_with_error!(&env, EscrowError::InspectorScoreBelowMinimumThresholdHighValueEscrow);
        }
    }

    fn create_escrow_core(env: &Env, buyer: &Address, request: EscrowCreateRequest) -> u32 {
        Self::create_escrow_core_with_features(
            env,
            buyer,
            request,
            EscrowFeatureOpts {
                min_funding_threshold: None,
                parent_escrow_id: None,
                creation_bond: None,
                funding_deadline_ledgers: None,
            },
        )
    }

    fn create_escrow_core_with_features(
        env: &Env,
        buyer: &Address,
        request: EscrowCreateRequest,
        features: EscrowFeatureOpts,
    ) -> u32 {
        let EscrowCreateRequest {
            seller,
            arbiter,
            amount,
            token,
            deadline,
            metadata_hash,
            sellers,
            auto_renew,
            renewal_count,
            buyer_inactivity_secs,
            min_lock_until,
            release_base,
            release_quote,
            release_comparison,
            release_threshold_price,
            arbiter_fee_bps,
            dispute_default_winner,
            auto_renew_max_renewals,
            auto_renew_interval_ledgers,
        } = request;

        if amount <= 0 {
            panic_with_error!(&env, EscrowError::EscrowAmountMustBePositive);
        }

        if deadline <= env.ledger().timestamp() {
            panic_with_error!(&env, EscrowError::DeadlineMustBeFuture);
        }

        if let Some(lock_until) = min_lock_until {
            if deadline <= lock_until {
                panic_with_error!(&env, EscrowError::DeadlineMustBeAfterMinLockUntil);
            }
        }

        if let Some(fee_bps) = arbiter_fee_bps {
            if fee_bps > MAX_ARBITER_FEE_BPS {
                panic_with_error!(&env, EscrowError::ArbiterFeeExceedsMaximum1000Bps);
            }
        }

        let has_any_release_condition = release_base.is_some()
            || release_quote.is_some()
            || release_comparison.is_some()
            || release_threshold_price.is_some();
        let has_full_release_condition = release_base.is_some()
            && release_quote.is_some()
            && release_comparison.is_some()
            && release_threshold_price.is_some();
        if has_any_release_condition && !has_full_release_condition {
            panic_with_error!(&env, EscrowError::IncompleteReleaseCondition);
        }

        if let Some(threshold) = release_threshold_price {
            if threshold <= 0 {
                panic_with_error!(&env, EscrowError::ReleaseConditionThresholdMustBePositive);
            }
        }

        if let Some(comparison) = release_comparison {
            if comparison != ORACLE_COMPARISON_LESS_OR_EQUAL
                && comparison != ORACLE_COMPARISON_GREATER_OR_EQUAL
            {
                panic_with_error!(&env, EscrowError::InvalidReleaseComparison);
            }
        }

        if let Some(threshold) = features.min_funding_threshold {
            if threshold <= 0 {
                panic_with_error!(&env, EscrowErrorExt5::MinFundingThresholdMustBePositive);
            }
        }

        let defer_principal = features.creation_bond.is_some();
        if let Some(bond) = features.creation_bond {
            if bond <= 0 {
                panic_with_error!(&env, EscrowErrorExt5::CreationBondMustBePositive);
            }
            let deadline_ledgers = features.funding_deadline_ledgers.unwrap_or(0);
            if deadline_ledgers == 0 {
                panic_with_error!(&env, EscrowErrorExt5::FundingDeadlineMustBePositive);
            }
        }

        if let Some(parent_id) = features.parent_escrow_id {
            let parent_exists: Option<Escrow> = env
                .storage()
                .persistent()
                .get(&DataKey::Escrow(parent_id));
            if parent_exists.is_none() {
                panic_with_error!(&env, EscrowErrorExt5::ParentEscrowNotFound);
            }
        }

        // Token whitelist validation
        Self::require_token_allowed(&env, &token);

        // Validate multi-party sellers if provided
        let resolved_sellers: Vec<(Address, u32)> = if sellers.is_empty() {
            // Single-seller mode: wrap seller with 10000 bps
            let mut v = Vec::new(env);
            v.push_back((seller.clone(), 10_000u32));
            v
        } else {
            if sellers.len() > 5 {
                panic_with_error!(&env, EscrowError::Maximum5SellersAllowed);
            }
            let mut total_bps: u32 = 0;
            for i in 0..sellers.len() {
                let (_, bps) = sellers.get(i).unwrap();
                total_bps += bps;
            }
            if total_bps != 10_000 {
                panic_with_error!(&env, EscrowError::SellerAllocationsMustSumTo10000Bps);
            }
            sellers
        };

        let client = token::Client::new(env, &token);

        // #797: Hold creation bond separately from principal.
        if let Some(bond) = features.creation_bond {
            client.transfer(buyer, &env.current_contract_address(), &bond);
        }

        // Transfer principal unless deferred behind a creation bond (#797).
        let funded_amount = if defer_principal {
            0i128
        } else {
            client.transfer(buyer, &env.current_contract_address(), &amount);
            amount
        };

        let escrow_id = Self::next_escrow_id(env);

        // Primary seller is the first in the list (or the passed seller for single-party)
        let primary_seller = if resolved_sellers.len() == 1 {
            resolved_sellers.get(0).unwrap().0
        } else {
            resolved_sellers.get(0).unwrap().0
        };

        let now = env.ledger().timestamp();

        Self::record_status_history(&env, escrow_id, EscrowStatus::Active);
        let escrow = Escrow {
            id: escrow_id,
            buyer: buyer.clone(),
            seller: primary_seller.clone(),
            arbiter: arbiter.clone(),
            amount: funded_amount,
            original_amount: amount,
            token: token.clone(),
            status: EscrowStatus::Active,
            created_at: now,
            deadline,
            metadata_hash: metadata_hash.clone(),
            sellers: resolved_sellers.clone(),
            extensions: EscrowExtensions {
                auto_renew,
                renewal_count,
                renewals_remaining: if renewal_count == 0 { 0 } else { renewal_count },
                dispute_timeout_seconds: None,
                buyer_inactivity_secs,
                min_lock_until,
                release_base,
                release_quote,
                release_comparison,
                release_threshold_price,
                arbiter_fee_bps,
                dispute_default_winner,
                required_collateral_bps: 0,
                collateral_forfeit_bps: 0,
                collateral_deposit_deadline: 0,
                collateral_amount: 0,
                delivery_proof_hash: None,
                inspector: None,
                auto_renew_max_renewals,
                auto_renew_interval_ledgers,
                renewals_completed: 0,
            },
            top_up_history: Vec::new(env),
            top_up_acknowledged: true,
        };

        // #1257: lock in the buyer's reputation-based protocol fee discount.
        let fee_discount_bps = Self::reputation_fee_discount_bps(env, buyer);
        if fee_discount_bps > 0 {
            env.storage()
                .persistent()
                .set(&DataKey3::FeeDiscountBps(escrow_id), &fee_discount_bps);
            env.storage().persistent().extend_ttl(
                &DataKey3::FeeDiscountBps(escrow_id),
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );
        }

        Self::save_escrow(env, escrow_id, &escrow);

        // #797: Persist bond + funding deadline; principal starts unfunded when deferred.
        if let Some(bond) = features.creation_bond {
            let deadline_ledgers = features.funding_deadline_ledgers.unwrap_or(0);
            env.storage()
                .persistent()
                .set(&DataKey3::CreationBond(escrow_id), &bond);
            env.storage().persistent().extend_ttl(
                &DataKey3::CreationBond(escrow_id),
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );
            let funding_deadline = env.ledger().sequence() + deadline_ledgers;
            env.storage()
                .persistent()
                .set(&DataKey3::FundingDeadlineLedger(escrow_id), &funding_deadline);
            env.storage().persistent().extend_ttl(
                &DataKey3::FundingDeadlineLedger(escrow_id),
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );
            env.storage()
                .persistent()
                .set(&DataKey3::PrincipalFunded(escrow_id), &false);
        } else {
            env.storage()
                .persistent()
                .set(&DataKey3::PrincipalFunded(escrow_id), &true);
        }

        // #800: Work authorization threshold
        let threshold = features.min_funding_threshold.unwrap_or(0);
        if threshold > 0 {
            env.storage()
                .persistent()
                .set(&DataKey3::MinFundingThreshold(escrow_id), &threshold);
            env.storage().persistent().extend_ttl(
                &DataKey3::MinFundingThreshold(escrow_id),
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );
        }
        let work_authorized = threshold == 0 || funded_amount >= threshold;
        env.storage()
            .persistent()
            .set(&DataKey3::WorkAuthorized(escrow_id), &work_authorized);
        env.storage().persistent().extend_ttl(
            &DataKey3::WorkAuthorized(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        if work_authorized && threshold > 0 {
            events::emit_work_authorized(env, escrow_id);
        }

        // #799: Register parent/child link
        if let Some(parent_id) = features.parent_escrow_id {
            env.storage()
                .persistent()
                .set(&DataKey3::ParentEscrow(escrow_id), &parent_id);
            env.storage().persistent().extend_ttl(
                &DataKey3::ParentEscrow(escrow_id),
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );
            let mut children: Vec<u32> = env
                .storage()
                .persistent()
                .get(&DataKey3::ChildEscrows(parent_id))
                .unwrap_or(Vec::new(env));
            children.push_back(escrow_id);
            env.storage()
                .persistent()
                .set(&DataKey3::ChildEscrows(parent_id), &children);
            env.storage().persistent().extend_ttl(
                &DataKey3::ChildEscrows(parent_id),
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );
        }

        // #150: Initialize LastBuyerAction to creation timestamp
        if buyer_inactivity_secs > 0 {
            env.storage()
                .persistent()
                .set(&DataKey::LastBuyerAction(escrow_id), &now);
            env.storage().persistent().extend_ttl(
                &DataKey::LastBuyerAction(escrow_id),
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );
        }

        // Store metadata separately with timestamp if provided
        if let Some(ref hash) = metadata_hash {
            env.storage().persistent().set(
                &DataKey::EscrowMetadata(escrow_id),
                &(hash.clone(), env.ledger().timestamp()),
            );
            env.storage().persistent().extend_ttl(
                &DataKey::EscrowMetadata(escrow_id),
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );
        }

        events::emit_escrow_created(
            env,
            escrow_id,
            buyer.clone(),
            primary_seller.clone(),
            arbiter,
            amount,
            token,
            deadline,
        );

        // Emit multi-party event if more than one seller
        if resolved_sellers.len() > 1 {
            events::emit_multi_party_escrow_created(env, escrow_id, 1, amount);
        }

        if let Some(lock_until) = escrow.extensions.min_lock_until {
            events::emit_escrow_time_locked(env, escrow_id, lock_until);
        }

        // Mint EscrowReceipt assigned to primary seller
        let receipt_id = Self::next_receipt_id(env);
        let receipt = EscrowReceipt {
            receipt_id,
            escrow_id,
            holder: primary_seller.clone(),
        };
        env.storage()
            .persistent()
            .set(&DataKey::EscrowReceipt(receipt_id), &receipt);
        env.storage()
            .persistent()
            .set(&DataKey::EscrowReceiptByEscrow(escrow_id), &receipt_id);
        env.storage().persistent().extend_ttl(
            &DataKey::EscrowReceipt(receipt_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        events::emit_escrow_receipt_minted(env, receipt_id, escrow_id, primary_seller);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);

        escrow_id
    }

    /// Create a new escrow with an explicit per-escrow dispute timeout override.
    /// Uses renewal_count > 0 to enable auto_renew while staying within Soroban's
    /// 10-parameter contract function limit.
    pub fn create_escrow_w_timeout(
        env: Env,
        buyer: Address,
        seller: Address,
        arbiter: Address,
        amount: i128,
        token: Address,
        deadline: u64,
        metadata_hash: Option<BytesN<32>>,
        sellers: Vec<(Address, u32)>,
        renewal_count: u32,
        dispute_timeout_seconds: u64,
    ) -> u32 {
        if dispute_timeout_seconds == 0 {
            panic_with_error!(&env, EscrowError::DisputeTimeoutSecondsMustBePositive);
        }

        let auto_renew = renewal_count > 0;
        let escrow_id = Self::create_escrow(
            env.clone(),
            buyer,
            seller,
            arbiter,
            amount,
            token,
            deadline,
            metadata_hash,
            sellers,
            auto_renew,
            renewal_count,
        );

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");
        escrow.extensions.dispute_timeout_seconds = Some(dispute_timeout_seconds);

        Self::save_escrow(&env, escrow_id, &escrow);

        escrow_id
    }

    /// Transfer an escrow receipt to a new holder. Only current holder may transfer.
    pub fn transfer_escrow_receipt(env: Env, caller: Address, receipt_id: u32, new_holder: Address) {
        Self::require_not_paused(&env);
        caller.require_auth();

        let mut receipt: EscrowReceipt = env
            .storage()
            .persistent()
            .get(&DataKey::EscrowReceipt(receipt_id))
            .expect("Receipt not found");

        if caller != receipt.holder {
            panic_with_error!(&env, EscrowError::OnlyCurrentHolderCanTransferReceipt);
        }

        // Block transfers for milestone escrows or pending partial releases
        if env.storage().persistent().has(&DataKey::EscrowMilestones(receipt.escrow_id)) {
            panic_with_error!(&env, EscrowError::ActiveMilestoneInProgress);
        }
        if env.storage().persistent().has(&DataKey::PendingPartialRelease(receipt.escrow_id)) {
            panic_with_error!(&env, EscrowError::ActiveMilestoneInProgress);
        }

        let old = receipt.holder.clone();
        receipt.holder = new_holder.clone();
        env.storage().persistent().set(&DataKey::EscrowReceipt(receipt_id), &receipt);
        env.storage().persistent().extend_ttl(
            &DataKey::EscrowReceipt(receipt_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        events::emit_escrow_receipt_transferred(&env, receipt_id, old, new_holder);
    }

    /// Read the escrow receipt for an escrow, if any.
    pub fn get_escrow_receipt(env: Env, escrow_id: u32) -> Option<EscrowReceipt> {
        if let Some(receipt_id) = env.storage().persistent().get::<_, u32>(&DataKey::EscrowReceiptByEscrow(escrow_id)) {
            return env.storage().persistent().get(&DataKey::EscrowReceipt(receipt_id));
        }
        None
    }

    /// Release escrowed funds to seller. Can be called by buyer or arbiter.
    pub fn release_escrow(env: Env, caller: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        caller.require_auth();

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        let renewal_source = escrow.clone();

        // #272: Block release if inspection is pending
        if escrow.status == EscrowStatus::AwaitingInspection {
            panic_with_error!(&env, EscrowError::InspectionPending);
        }

        if escrow.status == EscrowStatus::InspectionPassed {
            // Allow release from InspectionPassed — fall through
        } else if !Self::is_open_escrow_status(escrow.status) {
            panic_with_error!(&env, EscrowError::EscrowIsNotActive);
        }

        let multi_buyers_opt: Option<Vec<Address>> = env
            .storage()
            .persistent()
            .get(&DataKey2::MultiBuyerList(escrow_id));
        if let Some(multi_buyers) = multi_buyers_opt {
            // Multi-buyer escrows require unanimous buyer approval on direct release.
            let mut is_buyer = false;
            for b in multi_buyers.iter() {
                if b == caller {
                    is_buyer = true;
                    break;
                }
            }
            if !is_buyer {
                panic_with_error!(&env, EscrowError::OnlyListedBuyerCanApproveMultiBuyerRelease);
            }

            let mut approvals: Vec<Address> = env
                .storage()
                .persistent()
                .get(&DataKey2::MultiBuyerReleaseApprovals(escrow_id))
                .unwrap_or(Vec::new(&env));
            for a in approvals.iter() {
                if a == caller {
                    panic_with_error!(&env, EscrowError::BuyerHasAlreadyApprovedRelease);
                }
            }
            approvals.push_back(caller.clone());
            env.storage()
                .persistent()
                .set(&DataKey2::MultiBuyerReleaseApprovals(escrow_id), &approvals);
            env.storage().persistent().extend_ttl(
                &DataKey2::MultiBuyerReleaseApprovals(escrow_id),
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );

            if approvals.len() < multi_buyers.len() {
                env.storage()
                    .instance()
                    .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
                return;
            }
        } else if caller != escrow.buyer && caller != escrow.arbiter {
            panic_with_error!(&env, EscrowError::OnlyBuyerOrArbiterCanReleaseEscrow);
        }

        // #420: Block release if an active seller veto is present.
        // A veto is cleared only when admin calls override_seller_veto.
        let veto_ts_opt: Option<u64> = env
            .storage()
            .persistent()
            .get(&DataKey2::SellerVetoLastTimestamp(escrow_id));
        if let Some(veto_ts) = veto_ts_opt {
            let cooldown: u64 = env
                .storage()
                .instance()
                .get(&DataKey2::VetoCooldownSeconds)
                .unwrap_or(DEFAULT_VETO_COOLDOWN_SECONDS);
            if env.ledger().timestamp() < veto_ts + cooldown {
                panic_with_error!(&env, EscrowError::SellerVetoActive);
            }
        }

        // #366: Block release if seller has raised an active veto
        let veto_ts: Option<u64> = env
            .storage()
            .persistent()
            .get(&DataKey2::VetoTimestamp(escrow_id));
        if veto_ts.is_some() {
            panic_with_error!(&env, EscrowError::SellerVetoActive2);
        }

        Self::require_unlocked(&env, &escrow);

        // #150: Track buyer activity
        if caller == escrow.buyer {
            Self::update_last_buyer_action(&env, &escrow);
        }

        let total = escrow.amount;

        Self::transfer_to_sellers(&env, &escrow, total, escrow_id);
        Self::settle_fee_sponsorship_on_release(&env, escrow_id, &escrow.token);

        // #237: Return seller collateral on buyer-approved release
        let collateral: i128 = env
            .storage()
            .persistent()
            .get(&DataKey::SellerCollateral(escrow_id))
            .unwrap_or(0);
        if collateral > 0 {
            let client = token::Client::new(&env, &escrow.token);
            client.transfer(&env.current_contract_address(), &escrow.seller, &collateral);
            events::emit_collateral_returned(&env, escrow_id, escrow.seller.clone(), collateral);
            env.storage().persistent().remove(&DataKey::SellerCollateral(escrow_id));
        }

        // #797: Refund creation bond to buyer on normal completion.
        Self::refund_creation_bond_to_buyer(&env, escrow_id, &escrow);

        escrow.status = EscrowStatus::Released;
        Self::record_status_history(&env, escrow_id, EscrowStatus::Released);

        // Burn associated receipt atomically on release
        Self::burn_receipt_if_exists(&env, escrow_id);

        Self::save_escrow(&env, escrow_id, &escrow);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);

        Self::try_auto_renew(&env, escrow_id, &renewal_source);
    }

    /// Submit inspection result for an escrow (#316).
    /// Alias for `submit_inspection_report` supporting the #316 naming convention.
    pub fn submit_inspection_result(
        env: Env,
        inspector: Address,
        escrow_id: u32,
        approved: bool,
        report_hash: BytesN<32>,
    ) {
        Self::submit_inspection_report(env, inspector, escrow_id, approved, report_hash);
    }

    /// Trigger conditional release by verifying an on-chain oracle condition (#318).
    /// The escrow must have a `ConditionalRelease` condition set via `set_conditional_release`.
    /// Callable by anyone; panics if the condition is not yet met.
    pub fn trigger_conditional_release(env: Env, caller: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        // caller auth is enforced by release_escrow below; requiring it here too
        // fails with Error(Auth, ExistingValue).

        let condition: ConditionalRelease = env
            .storage()
            .persistent()
            .get(&DataKey2::ConditionalReleaseCondition(escrow_id))
            .expect("No conditional release set for this escrow");

        // Use the stored oracle address as the price feed source
        let oracle_addr: Address = env
            .storage()
            .instance()
            .get(&DataKey::OracleAddress)
            .expect("Oracle not configured");

        let oracle_client = oracle::OracleClient::new(&env, &oracle_addr);
        let condition_value: i128 = oracle_client
            .lastprice(&condition.oracle_contract, &condition.oracle_contract)
            .map(|pd| pd.price)
            .unwrap_or(0);

        if condition_value < condition.expected_value {
            panic_with_error!(&env, EscrowError::ConditionNotMet);
        }

        events::emit_conditional_release_triggered(
            &env,
            escrow_id,
            condition.oracle_contract,
            condition_value,
        );

        Self::release_escrow(env, caller, escrow_id);
    }

    /// Update the inspector assigned to an escrow. Requires mutual consent (#316).
    /// Both buyer and seller must call this function with the same `new_inspector`.
    pub fn update_inspector(
        env: Env,
        caller: Address,
        escrow_id: u32,
        new_inspector: Address,
    ) {
        Self::replace_inspector(env, caller, escrow_id, new_inspector);
    }

    /// Waive conditional release by mutual agreement (#318).
    /// Both buyer and seller must call this to remove the release condition.
    pub fn waive_release_condition(env: Env, caller: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        caller.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if caller != escrow.buyer && caller != escrow.seller {
            panic_with_error!(&env, EscrowError::OnlyBuyerOrSellerCanWaiveCondition);
        }

        // Check if condition exists
        if env
            .storage()
            .persistent()
            .get::<_, ConditionalRelease>(&DataKey2::ConditionalReleaseCondition(escrow_id))
            .is_none()
        {
            panic_with_error!(&env, EscrowError::NoConditionalReleaseSetEscrow);
        }

        // Track signatures
        if caller == escrow.buyer {
            env.storage()
                .persistent()
                .set(&DataKey2::BuyerWaiverSigned(escrow_id), &true);
        } else {
            env.storage()
                .persistent()
                .set(&DataKey2::SellerWaiverSigned(escrow_id), &true);
        }

        // Check if both have signed
        let buyer_signed: bool = env
            .storage()
            .persistent()
            .get(&DataKey2::BuyerWaiverSigned(escrow_id))
            .unwrap_or(false);
        let seller_signed: bool = env
            .storage()
            .persistent()
            .get(&DataKey2::SellerWaiverSigned(escrow_id))
            .unwrap_or(false);

        if buyer_signed && seller_signed {
            // Remove condition
            env.storage()
                .persistent()
                .remove(&DataKey2::ConditionalReleaseCondition(escrow_id));
            env.storage()
                .persistent()
                .remove(&DataKey2::BuyerWaiverSigned(escrow_id));
            env.storage()
                .persistent()
                .remove(&DataKey2::SellerWaiverSigned(escrow_id));

            events::emit_release_condition_waived(&env, escrow_id);
        }

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Submit evidence hash anchors for an escrow dispute workflow.
    pub fn submit_evidence(
        env: Env,
        party: Address,
        escrow_id: u32,
        evidence_hash: BytesN<32>,
        evidence_uri_hash: BytesN<32>,
    ) {
        Self::require_not_paused(&env);
        party.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if party != escrow.buyer && party != escrow.seller {
            panic_with_error!(&env, EscrowError::OnlyBuyerOrSellerCanSubmitEvidence);
        }

        // #150: Track buyer activity
        if party == escrow.buyer {
            Self::update_last_buyer_action(&env, &escrow);
        }

        let key = DataKey::Evidence(escrow_id, party.clone());
        let mut entries: Vec<EvidenceSubmission> = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or(Vec::new(&env));

        if entries.len() >= MAX_EVIDENCE_ENTRIES_PER_PARTY {
            panic_with_error!(&env, EscrowError::MaximumEvidenceEntriesReachedParty);
        }

        entries.push_back(EvidenceSubmission {
            evidence_hash: evidence_hash.clone(),
            evidence_uri_hash,
            submitted_at: env.ledger().timestamp(),
        });

        env.storage().persistent().set(&key, &entries);
        env.storage().persistent().extend_ttl(
            &key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_evidence_submitted(&env, escrow_id, party, evidence_hash);
    }

    /// #586: Attach a document hash to an escrow with an append-only history.
    /// Restricted to the buyer, seller, or arbiter of the escrow.
    /// Caps the number of documents per escrow at `MAX_DOCUMENTS_PER_ESCROW`.
    pub fn attach_document(
        env: Env,
        party: Address,
        escrow_id: u32,
        doc_hash: BytesN<32>,
        kind: Symbol,
    ) {
        Self::require_not_paused(&env);
        party.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if party != escrow.buyer && party != escrow.seller && party != escrow.arbiter {
            panic_with_error!(&env, EscrowErrorExt5::NotAuthorizedToAttachDocument);
        }

        let key = DataKey3::EscrowDocuments(escrow_id);
        let mut docs: Vec<Document> = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or(Vec::new(&env));

        if docs.len() >= MAX_DOCUMENTS_PER_ESCROW {
            panic_with_error!(&env, EscrowErrorExt5::DocumentsCapReached);
        }

        docs.push_back(Document {
            doc_hash: doc_hash.clone(),
            party: party.clone(),
            kind: kind.clone(),
            attached_at: env.ledger().timestamp(),
        });

        env.storage().persistent().set(&key, &docs);
        env.storage().persistent().extend_ttl(
            &key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_document_attached(
            &env,
            escrow_id,
            party,
            doc_hash,
            kind,
            env.ledger().timestamp(),
        );

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// #586: Get a page of documents attached to an escrow, oldest first.
    /// `start` is the offset; `limit` is the max number to return.
    pub fn get_documents(env: Env, escrow_id: u32, start: u32, limit: u32) -> Vec<Document> {
        let key = DataKey3::EscrowDocuments(escrow_id);
        let all: Vec<Document> = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or(Vec::new(&env));
        let total = all.len();
        let start_idx = start.min(total);
        let end_idx = (start_idx + limit).min(total);
        let mut result = Vec::new(&env);
        for i in start_idx..end_idx {
            result.push_back(all.get(i).unwrap());
        }
        result
    }

    /// Returns evidence submissions for buyer and seller in one call.
    pub fn get_evidence(env: Env, escrow_id: u32) -> Vec<(Address, Vec<EvidenceSubmission>)> {
        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        let mut all: Vec<(Address, Vec<EvidenceSubmission>)> = Vec::new(&env);

        let buyer_key = DataKey::Evidence(escrow_id, escrow.buyer.clone());
        let buyer_entries: Vec<EvidenceSubmission> = env
            .storage()
            .persistent()
            .get(&buyer_key)
            .unwrap_or(Vec::new(&env));
        if !buyer_entries.is_empty() {
            all.push_back((escrow.buyer.clone(), buyer_entries));
        }

        let seller_key = DataKey::Evidence(escrow_id, escrow.seller.clone());
        let seller_entries: Vec<EvidenceSubmission> = env
            .storage()
            .persistent()
            .get(&seller_key)
            .unwrap_or(Vec::new(&env));
        if !seller_entries.is_empty() {
            all.push_back((escrow.seller, seller_entries));
        }

        all
    }

    /// #1259: Arbiter asks the buyer or seller of a disputed escrow for additional
    /// evidence, with a response window in seconds. Only one open request per escrow.
    pub fn request_evidence(
        env: Env,
        arbiter: Address,
        escrow_id: u32,
        party: Address,
        response_window_seconds: u64,
    ) {
        Self::require_not_paused(&env);
        arbiter.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if escrow.status != EscrowStatus::Disputed
            && escrow.status != EscrowStatus::PartiallyDisputed
        {
            panic_with_error!(&env, EscrowErrorExt6::EvidenceRequestOnlyAllowedDisputedEscrow);
        }

        if arbiter != escrow.arbiter {
            panic_with_error!(&env, EscrowErrorExt6::OnlyArbiterCanRequestEvidence);
        }

        if party != escrow.buyer && party != escrow.seller {
            panic_with_error!(&env, EscrowErrorExt6::EvidenceRequestedPartyMustBeBuyerOrSeller);
        }

        if response_window_seconds == 0 {
            panic_with_error!(&env, EscrowErrorExt6::EvidenceResponseWindowMustBePositive);
        }

        let key = DataKey3::EvidenceRequest(escrow_id);
        if let Some(existing) = env.storage().persistent().get::<_, EvidenceRequest>(&key) {
            if existing.response_hash.is_none() && !existing.expired {
                panic_with_error!(&env, EscrowErrorExt6::EvidenceRequestAlreadyOpen);
            }
        }

        let counter_key = DataKey3::EvidenceRequestCounter(escrow_id);
        let previous_count: u32 = env.storage().persistent().get(&counter_key).unwrap_or(0);
        let request_id = previous_count + 1;

        let now = env.ledger().timestamp();
        let response_deadline = now.saturating_add(response_window_seconds);
        let request = EvidenceRequest {
            request_id,
            requested_by: arbiter.clone(),
            requested_party: party.clone(),
            requested_at: now,
            response_deadline,
            response_hash: None,
            responded_at: None,
            expired: false,
        };

        env.storage().persistent().set(&key, &request);
        env.storage()
            .persistent()
            .extend_ttl(&key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);

        env.storage().persistent().set(&counter_key, &request_id);
        env.storage().persistent().extend_ttl(
            &counter_key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_evidence_requested(
            &env,
            escrow_id,
            request_id,
            arbiter,
            party,
            response_deadline,
        );
    }

    /// #1259: The party named in the open evidence request answers it with an
    /// evidence hash. Must be called on or before the response deadline.
    pub fn respond_evidence_request(
        env: Env,
        party: Address,
        escrow_id: u32,
        evidence_hash: BytesN<32>,
    ) {
        Self::require_not_paused(&env);
        party.require_auth();

        let key = DataKey3::EvidenceRequest(escrow_id);
        let mut request: EvidenceRequest = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| panic_with_error!(&env, EscrowErrorExt6::NoOpenEvidenceRequest));

        if request.response_hash.is_some() || request.expired {
            panic_with_error!(&env, EscrowErrorExt6::NoOpenEvidenceRequest);
        }

        if party != request.requested_party {
            panic_with_error!(&env, EscrowErrorExt6::OnlyRequestedPartyCanRespondToEvidenceRequest);
        }

        let now = env.ledger().timestamp();
        if now > request.response_deadline {
            panic_with_error!(&env, EscrowErrorExt6::EvidenceResponseDeadlinePassed);
        }

        request.response_hash = Some(evidence_hash.clone());
        request.responded_at = Some(now);

        env.storage().persistent().set(&key, &request);
        env.storage()
            .persistent()
            .extend_ttl(&key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);

        events::emit_evidence_request_responded(
            &env,
            escrow_id,
            request.request_id,
            party,
            evidence_hash,
        );
    }

    /// #1259: Records a missed evidence deadline. Callable by anyone (keeper-style)
    /// once the response deadline has passed without a response.
    pub fn expire_evidence_request(env: Env, escrow_id: u32) {
        let key = DataKey3::EvidenceRequest(escrow_id);
        let mut request: EvidenceRequest = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| panic_with_error!(&env, EscrowErrorExt6::NoOpenEvidenceRequest));

        if request.response_hash.is_some() || request.expired {
            panic_with_error!(&env, EscrowErrorExt6::NoOpenEvidenceRequest);
        }

        if env.ledger().timestamp() <= request.response_deadline {
            panic_with_error!(&env, EscrowErrorExt6::EvidenceResponseDeadlineNotPassed);
        }

        request.expired = true;

        env.storage().persistent().set(&key, &request);
        env.storage()
            .persistent()
            .extend_ttl(&key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);

        events::emit_evidence_request_expired(
            &env,
            escrow_id,
            request.request_id,
            request.requested_party,
        );
    }

    /// #1259: Latest evidence request for an escrow, including whether it was
    /// answered (`response_hash`) or missed its deadline (`expired`).
    pub fn get_evidence_request(env: Env, escrow_id: u32) -> Option<EvidenceRequest> {
        env.storage()
            .persistent()
            .get(&DataKey3::EvidenceRequest(escrow_id))
    }

    /// Buyer pre-approves renewal cycles for a specific escrow chain.
    pub fn set_renewal_allowance(env: Env, buyer: Address, escrow_id: u32, total_renewals: u32) {
        Self::require_not_paused(&env);
        buyer.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if buyer != escrow.buyer {
            panic_with_error!(&env, EscrowError::OnlyBuyerCanSetRenewalAllowance);
        }

        if !escrow.extensions.auto_renew {
            panic_with_error!(&env, EscrowError::AutoRenewIsNotEnabledEscrow);
        }

        let total_amount = escrow.amount * total_renewals as i128;
        let expiration_ledger = env.ledger().sequence().saturating_add(100_000);
        let token_client = token::Client::new(&env, &escrow.token);
        token_client.approve(
            &buyer,
            &env.current_contract_address(),
            &total_amount,
            &expiration_ledger,
        );

        env.storage()
            .persistent()
            .set(&DataKey::RenewalAllowance(escrow_id), &total_renewals);
        env.storage().persistent().extend_ttl(
            &DataKey::RenewalAllowance(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
    }

    /// Buyer can disable auto-renew at any time.
    pub fn cancel_auto_renew(env: Env, buyer: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        buyer.require_auth();

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if buyer != escrow.buyer {
            panic_with_error!(&env, EscrowError::OnlyBuyerCanCancelAutoRenew);
        }

        escrow.extensions.auto_renew = false;
        escrow.extensions.renewals_remaining = 0;

        Self::save_escrow(&env, escrow_id, &escrow);
        env.storage().persistent().remove(&DataKey::RenewalAllowance(escrow_id));
    }

    /// Cancel future auto-renewals for an escrow configured with AutoRenewConfig.
    /// Buyer can call this at any time before the current period's release.
    /// After cancellation, no new renewal will be triggered on release.
    pub fn cancel_auto_renewal(env: Env, buyer: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        buyer.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if buyer != escrow.buyer {
            panic_with_error!(&env, EscrowError::OnlyBuyerCanCancelAutoRenewal);
        }

        if escrow.extensions.auto_renew_max_renewals.is_none() {
            panic_with_error!(&env, EscrowError::NoAutoRenewConfigSetEscrow);
        }

        env.storage()
            .persistent()
            .set(&DataKey2::AutoRenewalCancelled(escrow_id), &true);
        env.storage().persistent().extend_ttl(
            &DataKey2::AutoRenewalCancelled(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_auto_renewal_cancelled(&env, escrow_id);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Returns the ordered list of successor escrow IDs created by auto-renewals
    /// for the given original escrow ID.
    pub fn get_renewal_history(env: Env, escrow_id: u32) -> Vec<u32> {
        env.storage()
            .persistent()
            .get(&DataKey2::RenewalHistory(escrow_id))
            .unwrap_or(Vec::new(&env))
    }

    /// Returns the configured renewal allowance for an escrow.
    /// Default: 0 if never set (no pre-approved renewals).
    pub fn get_renewal_allowance(env: Env, escrow_id: u32) -> u32 {
        env.storage()
            .persistent()
            .get(&DataKey::RenewalAllowance(escrow_id))
            .unwrap_or(0)
    }

    /// Returns whether the buyer has cancelled future auto-renewals for this escrow.
    pub fn get_auto_renewal_cancelled(env: Env, escrow_id: u32) -> bool {
        env.storage()
            .persistent()
            .get(&DataKey2::AutoRenewalCancelled(escrow_id))
            .unwrap_or(false)
    }

    /// Release part of the escrowed funds to seller. Can be called by buyer or arbiter.
    pub fn partial_release(env: Env, caller: Address, escrow_id: u32, release_amount: i128) {
        Self::require_not_paused(&env);
        caller.require_auth();

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if !Self::is_open_escrow_status(escrow.status) {
            panic_with_error!(&env, EscrowError::EscrowIsNotActive);
        }

        if caller != escrow.buyer && caller != escrow.arbiter {
            panic_with_error!(&env, EscrowError::OnlyBuyerOrArbiterCanReleaseEscrow);
        }

        Self::require_unlocked(&env, &escrow);

        if release_amount <= 0 {
            panic_with_error!(&env, EscrowError::ReleaseAmountMustBePositive);
        }

        if release_amount > escrow.amount {
            panic_with_error!(&env, EscrowErrorExt::ReleaseAmountExceedsEscrowBalance);
        }

        let client = token::Client::new(&env, &escrow.token);
        client.transfer(
            &env.current_contract_address(),
            &escrow.seller,
            &release_amount,
        );

        escrow.amount -= release_amount;
        escrow.status = if escrow.amount == 0 {
            EscrowStatus::Released
        } else {
            EscrowStatus::PartiallyReleased
        };
        if escrow.amount == 0 {
            Self::settle_fee_sponsorship_on_release(&env, escrow_id, &escrow.token);
        }

        Self::save_escrow(&env, escrow_id, &escrow);

        events::emit_partial_released(&env, escrow_id, release_amount, escrow.amount);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    // --- Milestone-based escrow release (#136) ---

    /// Create a milestone-based escrow.
    ///
    /// `milestones[i].amount` must be positive and the sum of all milestone
    /// amounts must equal `total_amount`. Tokens for `total_amount` are
    /// transferred from `buyer` into the contract up front; each milestone is
    /// released independently via `approve_milestone`. When all milestones are
    /// approved, the escrow transitions automatically to `Released`.
    pub fn create_milestone_escrow(
        env: Env,
        buyer: Address,
        seller: Address,
        arbiter: Address,
        token: Address,
        deadline: u64,
        milestones: Vec<Milestone>,
    ) -> u32 {
        buyer.require_auth();

        if milestones.is_empty() {
            panic_with_error!(&env, EscrowErrorExt::AtLeastOneMilestoneRequired);
        }
        if milestones.len() > MAX_MILESTONES {
            panic_with_error!(&env, EscrowErrorExt::TooManyMilestones);
        }

        let mut total_amount: i128 = 0;
        for i in 0..milestones.len() {
            let m = milestones.get(i).unwrap();
            if m.amount <= 0 {
                panic_with_error!(&env, EscrowErrorExt::MilestoneAmountMustBePositive);
            }
            if m.status != MilestoneStatus::Pending {
                panic_with_error!(&env, EscrowErrorExt::NewMilestonesMustStartAsPending);
            }
            total_amount += m.amount;
        }

        let request = EscrowCreateRequest {
            seller,
            arbiter,
            amount: total_amount,
            token,
            deadline,
            metadata_hash: None,
            sellers: Vec::new(&env),
            auto_renew: false,
            renewal_count: 0,
            buyer_inactivity_secs: 0,
            min_lock_until: None,
            release_base: None,
            release_quote: None,
            release_comparison: None,
            release_threshold_price: None,
            arbiter_fee_bps: None,
            dispute_default_winner: None,
            auto_renew_max_renewals: None,

            auto_renew_interval_ledgers: None,
        };
        let escrow_id = Self::create_escrow_core(&env, &buyer, request);

        env.storage()
            .persistent()
            .set(&DataKey::EscrowMilestones(escrow_id), &milestones);
        env.storage().persistent().extend_ttl(
            &DataKey::EscrowMilestones(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        escrow_id
    }

    /// Approve a single milestone, releasing its `amount` to the seller.
    ///
    /// Callable by buyer or arbiter. The targeted milestone must be `Pending`.
    /// Disputed milestones do not block other milestones from being approved.
    /// When every milestone reaches a terminal state and at least one was
    /// approved, the escrow auto-transitions to `Released`.
    pub fn approve_milestone(
        env: Env,
        caller: Address,
        escrow_id: u32,
        milestone_index: u32,
    ) {
        caller.require_auth();

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if escrow.status == EscrowStatus::Released
            || escrow.status == EscrowStatus::Refunded
            || escrow.status == EscrowStatus::Resolved
        {
            panic_with_error!(&env, EscrowErrorExt::EscrowAlreadyTerminal);
        }

        if caller != escrow.buyer && caller != escrow.arbiter {
            panic_with_error!(&env, EscrowErrorExt::OnlyBuyerOrArbiterCanApproveMilestones);
        }

        let mut milestones: Vec<Milestone> = env
            .storage()
            .persistent()
            .get(&DataKey::EscrowMilestones(escrow_id))
            .expect("Escrow has no milestones");

        if milestone_index >= milestones.len() {
            panic_with_error!(&env, EscrowErrorExt::MilestoneIndexOutRange);
        }

        let mut milestone = milestones.get(milestone_index).unwrap();
        if milestone.status != MilestoneStatus::Pending {
            panic_with_error!(&env, EscrowErrorExt::MilestoneNotPending);
        }

        let client = token::Client::new(&env, &escrow.token);
        let recipient = Self::get_receipt_holder(&env, escrow_id).unwrap_or(escrow.seller.clone());
        client.transfer(&env.current_contract_address(), &recipient, &milestone.amount);

        let amount_released = milestone.amount;
        milestone.status = MilestoneStatus::Approved;
        milestones.set(milestone_index, milestone);

        env.storage()
            .persistent()
            .set(&DataKey::EscrowMilestones(escrow_id), &milestones);
        env.storage().persistent().extend_ttl(
            &DataKey::EscrowMilestones(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        // Auto-transition to Released when every milestone is in a terminal
        // state and at least one was approved.
        let mut all_terminal = true;
        let mut any_approved = false;
        for i in 0..milestones.len() {
            let m = milestones.get(i).unwrap();
            match m.status {
                MilestoneStatus::Pending => all_terminal = false,
                MilestoneStatus::Approved => any_approved = true,
                MilestoneStatus::Disputed => {}
            }
        }
        if all_terminal && any_approved && escrow.status == EscrowStatus::Active {
            escrow.status = EscrowStatus::Released;
            Self::record_status_history(&env, escrow_id, EscrowStatus::Released);
            // Burn receipt when milestones complete and escrow releases
            Self::burn_receipt_if_exists(&env, escrow_id);
            Self::save_escrow(&env, escrow_id, &escrow);
        }

        events::emit_milestone_approved(&env, escrow_id, milestone_index, amount_released);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Read the current milestone schedule for a milestone-based escrow.
    pub fn get_milestones(env: Env, escrow_id: u32) -> Vec<Milestone> {
        env.storage()
            .persistent()
            .get(&DataKey::EscrowMilestones(escrow_id))
            .expect("Escrow has no milestones")
    }

    /// Dispute an escrow. Can be called by buyer or seller.
    /// Pass `dispute_amount` equal to the full escrow amount for a full dispute,
    /// or less for a partial dispute (undisputed portion is released to seller immediately).
    pub fn dispute_escrow(
        env: Env,
        caller: Address,
        escrow_id: u32,
        reason: String,
        dispute_amount: i128,
    ) {
        Self::require_not_paused(&env);
        caller.require_auth();

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if !Self::is_open_escrow_status(escrow.status) {
            panic_with_error!(&env, EscrowError::EscrowIsNotActive);
        }

        if caller != escrow.buyer && caller != escrow.seller {
            panic_with_error!(&env, EscrowErrorExt::OnlyBuyerOrSellerCanDisputeEscrow);
        }

        if dispute_amount <= 0 || dispute_amount > escrow.amount {
            panic_with_error!(&env, EscrowErrorExt::DisputeAmountOutOfRange);
        }

        // #1255: cap the number of open disputes a single buyer may hold (0 = unlimited)
        let max_open_disputes = Self::get_max_open_disputes_per_buyer(env.clone());
        if max_open_disputes > 0
            && Self::buyer_open_dispute_count(&env, &escrow.buyer) >= max_open_disputes
        {
            panic_with_error!(&env, EscrowErrorExt5::MaxOpenDisputesPerBuyerReached);
        }

        // #150: Track buyer activity
        if caller == escrow.buyer {
            Self::update_last_buyer_action(&env, &escrow);
        }

        let released_amount = escrow.amount - dispute_amount;

        // Release undisputed portion to seller immediately
        if released_amount > 0 {
            let client = token::Client::new(&env, &escrow.token);
            client.transfer(
                &env.current_contract_address(),
                &escrow.seller,
                &released_amount,
            );
        }

        escrow.amount = dispute_amount;
        let old_status = escrow.status;
        escrow.status = if released_amount > 0 {
            EscrowStatus::PartiallyDisputed
        } else {
            EscrowStatus::Disputed
        };
        
        // #578: Update active dispute count
        Self::update_dispute_count(&env, &escrow.buyer, old_status, escrow.status);

        // Record status transition in history
        Self::record_status_history(&env, escrow_id, escrow.status);

        Self::save_escrow(&env, escrow_id, &escrow);

        let dispute = Dispute {
            escrow_id,
            reason: reason.clone(),
            created_at: Self::escrow_clock(&env, escrow_id),
            resolved: false,
            dispute_amount,
            timeout_seconds: escrow.extensions.dispute_timeout_seconds,
        };
        env.storage()
            .persistent()
            .set(&DataKey::Dispute(escrow_id), &dispute);
        env.storage().persistent().extend_ttl(
            &DataKey::Dispute(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        // Record dispute deadline start timestamp for timeout tracking
        let now = Self::escrow_clock(&env, escrow_id);
        env.storage()
            .persistent()
            .set(&DataKey::DisputeDeadlineStart(escrow_id), &now);
        env.storage().persistent().extend_ttl(
            &DataKey::DisputeDeadlineStart(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        if released_amount > 0 {
            events::emit_partial_dispute_raised(&env, escrow_id, dispute_amount, released_amount);
        } else {
            events::emit_escrow_disputed(&env, escrow_id, caller, reason);
        }

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Resolve a dispute. Only arbiter can call this.
    /// `buyer_percent` is 0–100; seller receives the remainder.
    /// Use 100 for full buyer win, 0 for full seller win, or any value in between for a split.
    /// If a cooling-off window is configured, the escrow enters CoolingOff state and funds
    /// are NOT moved until `finalize_resolution` is called after the window expires.
    pub fn resolve_dispute(env: Env, arbiter: Address, escrow_id: u32, buyer_percent: u32, rationale_hash: BytesN<32>) {
        Self::require_not_paused(&env);
        arbiter.require_auth();

        if buyer_percent > 100 {
            panic_with_error!(&env, EscrowErrorExt::BuyerPercentMustBeBetween0And100);
        }

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if escrow.status != EscrowStatus::Disputed
            && escrow.status != EscrowStatus::PartiallyDisputed
        {
            panic_with_error!(&env, EscrowErrorExt::EscrowIsNotDisputed);
        }

        if arbiter != escrow.arbiter {
            panic_with_error!(&env, EscrowErrorExt::OnlyArbiterCanResolveDispute);
        }

        // #977: an arbiter ruling supersedes any open settlement offer
        env.storage()
            .persistent()
            .remove(&DataKey3::SettlementOffer(escrow_id));

        let cooling_off_seconds: u64 = env
            .storage()
            .instance()
            .get(&DataKey2::ResolutionCoolingOffSeconds)
            .unwrap_or(0);

        if cooling_off_seconds > 0 {
            // Enter cooling-off state — record verdict, do NOT move funds yet
            let verdict = PendingVerdict {
                buyer_percent,
                arbiter: arbiter.clone(),
                recorded_at: env.ledger().timestamp(),
                rationale_hash: rationale_hash.clone(),
            };
            env.storage()
                .persistent()
                .set(&DataKey2::PendingVerdict(escrow_id), &verdict);
            env.storage().persistent().extend_ttl(
                &DataKey2::PendingVerdict(escrow_id),
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );

            let old_status = escrow.status;
            escrow.status = EscrowStatus::CoolingOff;
            
            // #578: Update active dispute count (CoolingOff is not a dispute state)
            Self::update_dispute_count(&env, &escrow.buyer, old_status, EscrowStatus::CoolingOff);
            
            Self::record_status_history(&env, escrow_id, EscrowStatus::CoolingOff);
            Self::save_escrow(&env, escrow_id, &escrow);

            events::emit_arbiter_verdict_recorded(&env, escrow_id, arbiter.clone(), buyer_percent, rationale_hash);
            events::emit_resolution_cooling_off(&env, escrow_id, buyer_percent, arbiter, env.ledger().timestamp() + cooling_off_seconds);

            env.storage()
                .instance()
                .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
            return;
        }

        // No cooling-off configured — execute immediately (legacy path)
        events::emit_arbiter_verdict_recorded(&env, escrow_id, arbiter.clone(), buyer_percent, rationale_hash.clone());
        Self::execute_verdict(&env, escrow_id, escrow, buyer_percent, arbiter, rationale_hash);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Flag a procedural error during the cooling-off window.
    /// Only the losing party (buyer if seller wins, seller if buyer wins) may call this.
    /// Pauses fund release and escalates to admin queue.
    pub fn flag_resolution_error(env: Env, caller: Address, escrow_id: u32, reason_hash: BytesN<32>) {
        Self::require_not_paused(&env);
        caller.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if escrow.status != EscrowStatus::CoolingOff {
            panic_with_error!(&env, EscrowErrorExt::EscrowIsNotCoolingOffState);
        }

        let verdict: PendingVerdict = env
            .storage()
            .persistent()
            .get(&DataKey2::PendingVerdict(escrow_id))
            .expect("No pending verdict");

        // Only buyer or seller may flag
        if caller != escrow.buyer && caller != escrow.seller {
            panic_with_error!(&env, EscrowErrorExt::OnlyBuyerOrSellerCanFlagResolutionError);
        }

        // Only the losing party may flag a resolution error.
        // - buyer_percent == 100  → buyer won outright; seller lost → only seller may flag
        // - buyer_percent == 0    → seller won outright; buyer lost → only buyer may flag
        // - 0 < buyer_percent < 100 → split verdict; both parties received something, so
        //   either may flag (neither is an unambiguous "winner").
        let buyer_won_outright = verdict.buyer_percent == 100;
        let seller_won_outright = verdict.buyer_percent == 0;
        if buyer_won_outright && caller == escrow.buyer {
            // Buyer won — buyer is NOT the losing party
            panic_with_error!(&env, EscrowErrorExt4::OnlyLosingPartyCanFlagResolutionError);
        }
        if seller_won_outright && caller == escrow.seller {
            // Seller won — seller is NOT the losing party
            panic_with_error!(&env, EscrowErrorExt4::OnlyLosingPartyCanFlagResolutionError);
        }

        // Enforce cooling-off window has not expired
        let cooling_off_seconds: u64 = env
            .storage()
            .instance()
            .get(&DataKey2::ResolutionCoolingOffSeconds)
            .unwrap_or(0);
        let now = env.ledger().timestamp();
        if now > verdict.recorded_at + cooling_off_seconds {
            panic_with_error!(&env, EscrowErrorExt::CoolingOffWindowHasExpired);
        }

        // Prevent duplicate flags
        if env.storage().persistent().has(&DataKey2::ResolutionFlag(escrow_id)) {
            panic_with_error!(&env, EscrowErrorExt::ResolutionAlreadyFlagged);
        }

        env.storage()
            .persistent()
            .set(&DataKey2::ResolutionFlag(escrow_id), &(caller.clone(), reason_hash.clone()));
        env.storage().persistent().extend_ttl(
            &DataKey2::ResolutionFlag(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_resolution_flagged(&env, escrow_id, caller, reason_hash);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Finalize a resolution after the cooling-off window has elapsed with no flag.
    /// Anyone can call this once the window expires.
    pub fn finalize_resolution(env: Env, escrow_id: u32) {
        Self::require_not_paused(&env);

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if escrow.status != EscrowStatus::CoolingOff {
            panic_with_error!(&env, EscrowErrorExt::EscrowIsNotCoolingOffState);
        }

        let verdict: PendingVerdict = env
            .storage()
            .persistent()
            .get(&DataKey2::PendingVerdict(escrow_id))
            .expect("No pending verdict");

        let cooling_off_seconds: u64 = env
            .storage()
            .instance()
            .get(&DataKey2::ResolutionCoolingOffSeconds)
            .unwrap_or(0);

        let now = env.ledger().timestamp();
        if now <= verdict.recorded_at + cooling_off_seconds {
            panic_with_error!(&env, EscrowErrorExt::CoolingOffWindowHasNotElapsed);
        }

        // Ensure no unresolved flag is blocking release
        if env.storage().persistent().has(&DataKey2::ResolutionFlag(escrow_id)) {
            panic_with_error!(&env, EscrowErrorExt::ResolutionIsFlaggedAdminMustReviewBeforeFinalization);
        }

        let buyer_percent = verdict.buyer_percent;
        let arbiter = verdict.arbiter.clone();
        let rationale_hash = verdict.rationale_hash.clone();

        // Clean up verdict
        env.storage().persistent().remove(&DataKey2::PendingVerdict(escrow_id));

        Self::execute_verdict(&env, escrow_id, escrow, buyer_percent, arbiter, rationale_hash);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Admin clears a resolution flag (after review) and allows finalization to proceed.
    pub fn clear_resolution_flag(env: Env, admin: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        admin.require_auth();
        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Not initialized");
        if admin != stored_admin {
            panic_with_error!(&env, EscrowErrorExt::OnlyAdminCanClearResolutionFlags);
        }

        if !env.storage().persistent().has(&DataKey2::ResolutionFlag(escrow_id)) {
            panic_with_error!(&env, EscrowErrorExt::NoFlagToClear);
        }

        env.storage().persistent().remove(&DataKey2::ResolutionFlag(escrow_id));

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Admin sets the global cooling-off window in seconds (0 = disabled).
    pub fn set_resolution_cooloff_secs(env: Env, admin: Address, seconds: u64) {
        Self::require_not_paused(&env);
        admin.require_auth();
        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Not initialized");
        if admin != stored_admin {
            panic_with_error!(&env, EscrowErrorExt::OnlyAdminCanConfigureCoolingOffPeriod);
        }

        env.storage()
            .instance()
            .set(&DataKey2::ResolutionCoolingOffSeconds, &seconds);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Internal: execute a verdict (transfer funds per buyer_percent split).
    fn execute_verdict(env: &Env, escrow_id: u32, mut escrow: Escrow, buyer_percent: u32, arbiter: Address, rationale_hash: BytesN<32>) {
        let client = token::Client::new(env, &escrow.token);

        let arbiter_fee_bps = Self::effective_arbiter_fee_bps(env, &escrow);
        let arbiter_fee = (escrow.amount * arbiter_fee_bps as i128) / 10_000;

        if arbiter_fee > 0 {
            client.transfer(&env.current_contract_address(), &arbiter, &arbiter_fee);
            events::emit_arbiter_fee_paid(env, escrow_id, arbiter.clone(), arbiter_fee);
            Self::record_bounty_disbursement(env, escrow_id, arbiter_fee);
        }

        let fee_bps = Self::effective_protocol_fee_bps(env, escrow_id, &escrow.token);
        let full_protocol_fee = (escrow.amount * fee_bps as i128) / 10_000;

        // Fee sponsorship: a full refund to the buyer returns the sponsorship;
        // otherwise the sponsorship covers the fee and only any shortfall is
        // deducted from the escrowed amount.
        let sponsored_fee = if buyer_percent == 100 {
            Self::refund_fee_sponsorship(env, escrow_id, &escrow.token);
            0
        } else {
            Self::consume_fee_sponsorship(env, escrow_id, &escrow.token, full_protocol_fee)
        };
        let protocol_fee = full_protocol_fee - sponsored_fee;

        if protocol_fee > 0 {
            Self::route_protocol_fee(env, escrow_id, &escrow.token, protocol_fee);
            Self::record_bounty_disbursement(env, escrow_id, protocol_fee);
        }

        let distributable = escrow.amount - protocol_fee - arbiter_fee;

        if distributable < 0 {
            panic_with_error!(&env, EscrowErrorExt::FeeConfigurationExceedsEscrowAmount);
        }

        // --- Insurance double-payment prevention ---
        // If a party already received an insurance payout while this escrow was
        // disputed, that amount must be deducted from their verdict payout so
        // total receipts (insurance + verdict) never exceed `escrow.amount`.
        let insurance_paid: i128 = env
            .storage()
            .persistent()
            .get(&DataKey::InsuranceClaimed(escrow_id))
            .unwrap_or(0);

        let seller_percent = 100 - buyer_percent;

        let raw_buyer_amount = (distributable * buyer_percent as i128) / 100;
        let raw_seller_amount = distributable - raw_buyer_amount;

        // Deduct insurance from whichever party actually claimed it (floor at 0).
        // The claimant is recorded in InsuranceClaimRecord when the claim is made;
        // deducting based on verdict share size (rather than claimant identity)
        // would wrongly reduce the other party's payout when the claimant loses.
        let (buyer_amount, seller_amount) = if insurance_paid > 0 {
            let claim_record: InsuranceClaimRecord = env
                .storage()
                .persistent()
                .get(&DataKey2::InsuranceClaimRecord(escrow_id))
                .expect("InsuranceClaimRecord must exist when InsuranceClaimed is set");
            if claim_record.claimant == escrow.buyer {
                let buyer_net = (raw_buyer_amount - insurance_paid).max(0);
                (buyer_net, raw_seller_amount)
            } else {
                let seller_net = (raw_seller_amount - insurance_paid).max(0);
                (raw_buyer_amount, seller_net)
            }
        } else {
            (raw_buyer_amount, raw_seller_amount)
        };

        if buyer_amount > 0 {
            Self::transfer_to_buyers(env, &escrow, buyer_amount, escrow_id);
        }
        if seller_amount > 0 {
            client.transfer(
                &env.current_contract_address(),
                &escrow.seller,
                &seller_amount,
            );
        }

        // #237: Handle seller collateral
        let collateral: i128 = env
            .storage()
            .persistent()
            .get(&DataKey::SellerCollateral(escrow_id))
            .unwrap_or(0);
        if collateral > 0 {
            if buyer_percent > 0 {
                // Buyer-favour: forfeit collateral_forfeit_bps to buyer, return remainder to seller.
                // Scale the forfeiture by how decisively the verdict went against the seller —
                // a 1%-buyer verdict should not forfeit the same amount as a 100%-buyer verdict.
                // Full configured bps applies only at buyer_percent == 100; smaller buyer shares
                // forfeit proportionally less.
                let forfeit = (collateral * escrow.extensions.collateral_forfeit_bps as i128
                    * buyer_percent as i128)
                    / (10_000 * 100);
                let returned = collateral - forfeit;
                if forfeit > 0 {
                    Self::transfer_to_buyers(env, &escrow, forfeit, escrow_id);
                    events::emit_collateral_forfeited(env, escrow_id, forfeit, escrow.buyer.clone());
                }
                if returned > 0 {
                    client.transfer(&env.current_contract_address(), &escrow.seller, &returned);
                    events::emit_collateral_returned(env, escrow_id, escrow.seller.clone(), returned);
                }
            } else {
                // Seller-favour: return full collateral
                client.transfer(&env.current_contract_address(), &escrow.seller, &collateral);
                events::emit_collateral_returned(env, escrow_id, escrow.seller.clone(), collateral);
            }
            env.storage().persistent().remove(&DataKey::SellerCollateral(escrow_id));
        }

        let old_status = escrow.status;
        escrow.status = if buyer_percent == 100 {
            EscrowStatus::Refunded
        } else if buyer_percent == 0 {
            EscrowStatus::Released
        } else {
            EscrowStatus::Resolved
        };
        
        // #578: Update active dispute count
        Self::update_dispute_count(env, &escrow.buyer, old_status, escrow.status);
        
        // Record status transition in history
        Self::record_status_history(env, escrow_id, escrow.status);

        Self::save_escrow(env, escrow_id, &escrow);

        if let Some(mut dispute) = env
            .storage()
            .persistent()
            .get::<DataKey, Dispute>(&DataKey::Dispute(escrow_id))
        {
            dispute.resolved = true;
            env.storage()
                .persistent()
                .set(&DataKey::Dispute(escrow_id), &dispute);
        }

        events::emit_dispute_resolved_split(
            env,
            escrow_id,
            buyer_percent,
            seller_percent,
            buyer_amount,
            seller_amount,
            arbiter.clone(),
        );
        let release_to_seller = buyer_percent == 0;
        events::emit_dispute_resolved(env, escrow_id, release_to_seller, arbiter.clone());
        events::emit_resolution_finalized(env, escrow_id, buyer_percent, arbiter.clone());

        // #1067: Persist the finalized ruling for future retrieval via get_ruling.
        let ruling = EscrowRuling {
            buyer_percent,
            arbiter: arbiter.clone(),
            rationale_hash: rationale_hash.clone(),
            recorded_at: env.ledger().timestamp(),
        };
        env.storage()
            .persistent()
            .set(&DataKey3::EscrowRuling(escrow_id), &ruling);
        env.storage().persistent().extend_ttl(
            &DataKey3::EscrowRuling(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        // #357: Update inspector reputation score on each ruling
        if let Some(inspector) = escrow.extensions.inspector.clone() {
            Self::record_inspector_ruling(env, &inspector, true);
        }

        // Report outright verdicts to the reputation registry (best-effort; a
        // failed report never blocks resolution). A split verdict has no single
        // winner or loser, so nothing is reported for it.
        if buyer_percent == 100 {
            reputation::report_outcome(env, &escrow.buyer, &escrow.seller);
        } else if buyer_percent == 0 {
            reputation::report_outcome(env, &escrow.seller, &escrow.buyer);
        }
    }

    /// Returns true when an unresolved dispute has exceeded its timeout window.
    /// Uses per-escrow dispute timeout when set, otherwise falls back to admin default.
    pub fn check_escalation(env: Env, escrow_id: u32) -> bool {
        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if escrow.status != EscrowStatus::Disputed && escrow.status != EscrowStatus::PartiallyDisputed {
            return false;
        }

        let dispute: Dispute = env
            .storage()
            .persistent()
            .get(&DataKey::Dispute(escrow_id))
            .expect("Dispute not found");

        if dispute.resolved {
            return false;
        }

        let default_timeout: u64 = env
            .storage()
            .instance()
            .get(&DataKey::DefaultDisputeTimeout)
            .unwrap_or(DEFAULT_DISPUTE_TIMEOUT_SECONDS);
        let effective_timeout = dispute.timeout_seconds.unwrap_or(default_timeout);

        let elapsed = Self::escrow_clock(&env, escrow_id).saturating_sub(dispute.created_at);
        if elapsed > effective_timeout {
            events::emit_dispute_escalated(&env, escrow_id, effective_timeout);
            return true;
        }

        false
    }

    /// Admin updates the default dispute escalation timeout (seconds).
    pub fn update_default_dispute_timeout(env: Env, admin: Address, timeout_seconds: u64) {
        Self::require_admin(&env, &admin);
        if timeout_seconds == 0 {
            panic_with_error!(&env, EscrowErrorExt::TimeoutMustBePositive);
        }

        env.storage()
            .instance()
            .set(&DataKey::DefaultDisputeTimeout, &timeout_seconds);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    pub fn get_default_dispute_timeout(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&DataKey::DefaultDisputeTimeout)
            .unwrap_or(DEFAULT_DISPUTE_TIMEOUT_SECONDS)
    }

    /// Set the global default winner for dispute timeouts. Admin only.
    pub fn set_default_dispute_winner(env: Env, admin: Address, winner: DisputeDefaultWinner) {
        Self::require_admin(&env, &admin);
        env.storage()
            .instance()
            .set(&DataKey::DefaultDisputeWinner, &winner);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    pub fn get_default_dispute_winner(env: Env) -> DisputeDefaultWinner {
        env.storage()
            .instance()
            .get(&DataKey::DefaultDisputeWinner)
            .unwrap_or(DisputeDefaultWinner::Buyer)
    }

    /// Admin updates the max top-up multiplier (e.g., 3 = max 3x original amount).
    pub fn update_max_topup_multiplier(env: Env, admin: Address, multiplier: u32) {
        Self::require_admin(&env, &admin);
        if multiplier == 0 {
            panic_with_error!(&env, EscrowErrorExt::MultiplierMustBePositive);
        }

        env.storage()
            .instance()
            .set(&DataKey::MaxTopupMultiplier, &multiplier);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    pub fn get_max_topup_multiplier(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::MaxTopupMultiplier)
            .unwrap_or(DEFAULT_MAX_TOPUP_MULTIPLIER)
    }

    /// Admin updates the partial release response deadline in seconds
    pub fn set_partial_release_deadline(env: Env, admin: Address, deadline: u64) {
        Self::require_admin(&env, &admin);
        if deadline == 0 {
            panic_with_error!(&env, EscrowErrorExt::DeadlineMustBePositive);
        }

        env.storage()
            .instance()
            .set(&DataKey::PartialReleaseResponseDeadline, &deadline);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    pub fn get_partial_release_deadline(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&DataKey::PartialReleaseResponseDeadline)
            .unwrap_or(DEFAULT_PARTIAL_RELEASE_RESPONSE_DEADLINE)
    }

    /// Enforce dispute timeout: release funds to default winner if arbiter fails to resolve within deadline.
    /// Can be called by anyone after the deadline has passed.
    pub fn enforce_dispute_timeout(env: Env, escrow_id: u32) {
        Self::require_not_paused(&env);

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        // Check if there's a dispute record first
        let dispute: Option<Dispute> = env
            .storage()
            .persistent()
            .get(&DataKey::Dispute(escrow_id));

        let dispute = match dispute {
            Some(d) => d,
            None => panic_with_error!(&env, EscrowErrorExt::EscrowIsNotDisputed),
        };

        if dispute.resolved {
            panic_with_error!(&env, EscrowErrorExt::DisputeAlreadyResolved);
        }

        if escrow.status != EscrowStatus::Disputed
            && escrow.status != EscrowStatus::PartiallyDisputed
        {
            panic_with_error!(&env, EscrowErrorExt::EscrowIsNotDisputed);
        }

        // Get dispute deadline start timestamp
        let deadline_start: u64 = env
            .storage()
            .persistent()
            .get(&DataKey::DisputeDeadlineStart(escrow_id))
            .expect("Dispute deadline start not found");

        // Determine effective timeout
        let default_timeout: u64 = env
            .storage()
            .instance()
            .get(&DataKey::DefaultDisputeTimeout)
            .unwrap_or(DEFAULT_DISPUTE_TIMEOUT_SECONDS);
        let effective_timeout = dispute.timeout_seconds.unwrap_or(default_timeout);

        // Check if deadline has passed (force-majeure hold time is excluded)
        let now = Self::escrow_clock(&env, escrow_id);
        let elapsed = now.saturating_sub(deadline_start);
        // The timeout must have strictly passed, not merely been reached.
        if elapsed <= effective_timeout {
            panic_with_error!(&env, EscrowErrorExt::DisputeTimeoutDeadlineHasNotPassedYet);
        }

        // Determine default winner
        let default_winner_u32 = escrow
            .extensions
            .dispute_default_winner
            .unwrap_or_else(|| {
                let stored_winner: DisputeDefaultWinner = env
                    .storage()
                    .instance()
                    .get(&DataKey::DefaultDisputeWinner)
                    .unwrap_or(DisputeDefaultWinner::Buyer);
                stored_winner as u32
            });

        let default_winner_enum = match default_winner_u32 {
            0 => DisputeDefaultWinner::Buyer,
            1 => DisputeDefaultWinner::Seller,
            _ => DisputeDefaultWinner::Buyer,
        };

        // Increment arbiter timeout counter
        let arbiter_timeout_count: u32 = env
            .storage()
            .persistent()
            .get(&DataKey::ArbiterTimeoutCount(escrow.arbiter.clone()))
            .unwrap_or(0);
        env.storage().persistent().set(
            &DataKey::ArbiterTimeoutCount(escrow.arbiter.clone()),
            &(arbiter_timeout_count + 1),
        );
        env.storage().persistent().extend_ttl(
            &DataKey::ArbiterTimeoutCount(escrow.arbiter.clone()),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        // Release funds to default winner
        let client = token::Client::new(&env, &escrow.token);
        let release_to_seller = matches!(default_winner_enum, DisputeDefaultWinner::Seller);

        let old_status = escrow.status;
        if release_to_seller {
            client.transfer(
                &env.current_contract_address(),
                &escrow.seller,
                &escrow.amount,
            );
            Self::settle_fee_sponsorship_on_release(&env, escrow_id, &escrow.token);
            escrow.status = EscrowStatus::Released;
            
            // #578: Update active dispute count
            Self::update_dispute_count(&env, &escrow.buyer, old_status, EscrowStatus::Released);
            
            Self::record_status_history(&env, escrow_id, EscrowStatus::Released);
        } else {
            Self::transfer_to_buyers(&env, &escrow, escrow.amount, escrow_id);
            Self::refund_fee_sponsorship(&env, escrow_id, &escrow.token);
            escrow.status = EscrowStatus::Refunded;
            
            // #578: Update active dispute count
            Self::update_dispute_count(&env, &escrow.buyer, old_status, EscrowStatus::Refunded);

            Self::record_status_history(&env, escrow_id, EscrowStatus::Refunded);
        }

        // Burn any receipt in either case
        Self::burn_receipt_if_exists(&env, escrow_id);

        Self::save_escrow(&env, escrow_id, &escrow);

        // Mark dispute as resolved
        let mut resolved_dispute = dispute;
        resolved_dispute.resolved = true;
        env.storage()
            .persistent()
            .set(&DataKey::Dispute(escrow_id), &resolved_dispute);

        events::emit_dispute_timed_out(
            &env,
            escrow_id,
            escrow.arbiter.clone(),
            default_winner_enum,
            elapsed,
        );
        events::emit_arbiter_timeout_penalty_applied(
            &env,
            escrow.arbiter,
            arbiter_timeout_count + 1,
        );

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    // ── #977: Mutual settlement offers ────────────────────────────────────────

    fn load_disputed_escrow_for_party(env: &Env, caller: &Address, escrow_id: u32) -> Escrow {
        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");
        if escrow.status != EscrowStatus::Disputed
            && escrow.status != EscrowStatus::PartiallyDisputed
        {
            panic_with_error!(env, EscrowErrorExt::EscrowIsNotDisputed);
        }
        if *caller != escrow.buyer && *caller != escrow.seller {
            panic_with_error!(env, EscrowErrorExt5::OnlyBuyerOrSellerCanSettle);
        }
        escrow
    }

    /// Propose a split of the disputed amount. Replaces any earlier offer.
    pub fn propose_settlement(env: Env, caller: Address, escrow_id: u32, seller_amount: i128) {
        Self::require_not_paused(&env);
        caller.require_auth();
        let escrow = Self::load_disputed_escrow_for_party(&env, &caller, escrow_id);
        if seller_amount < 0 || seller_amount > escrow.amount {
            panic_with_error!(&env, EscrowErrorExt5::SettlementAmountOutOfRange);
        }
        let offer = SettlementOffer {
            proposer: caller.clone(),
            seller_amount,
            created_at: env.ledger().timestamp(),
        };
        let key = DataKey3::SettlementOffer(escrow_id);
        env.storage().persistent().set(&key, &offer);
        env.storage()
            .persistent()
            .extend_ttl(&key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        events::emit_settlement_proposed(&env, escrow_id, caller, seller_amount);
    }

    /// Accept the counterparty's settlement offer. No arbiter fee is charged.
    pub fn accept_settlement(env: Env, caller: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        caller.require_auth();
        let mut escrow = Self::load_disputed_escrow_for_party(&env, &caller, escrow_id);
        let key = DataKey3::SettlementOffer(escrow_id);
        let offer: SettlementOffer = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| panic_with_error!(&env, EscrowErrorExt5::NoSettlementOffer));
        if offer.proposer == caller {
            panic_with_error!(&env, EscrowErrorExt5::ProposerCannotAcceptOwnOffer);
        }
        env.storage().persistent().remove(&key);

        let client = token::Client::new(&env, &escrow.token);
        let buyer_amount = escrow.amount - offer.seller_amount;
        if offer.seller_amount > 0 {
            client.transfer(&env.current_contract_address(), &escrow.seller, &offer.seller_amount);
        }
        if buyer_amount > 0 {
            Self::transfer_to_buyers(&env, &escrow, buyer_amount, escrow_id);
        }
        // No fees are taken on a mutual settlement: return any sponsorship and collateral.
        Self::refund_fee_sponsorship(&env, escrow_id, &escrow.token);
        let collateral: i128 = env
            .storage()
            .persistent()
            .get(&DataKey::SellerCollateral(escrow_id))
            .unwrap_or(0);
        if collateral > 0 {
            client.transfer(&env.current_contract_address(), &escrow.seller, &collateral);
            env.storage().persistent().remove(&DataKey::SellerCollateral(escrow_id));
        }
        Self::burn_receipt_if_exists(&env, escrow_id);

        let old_status = escrow.status;
        escrow.status = EscrowStatus::Resolved;
        Self::update_dispute_count(&env, &escrow.buyer, old_status, escrow.status);
        Self::record_status_history(&env, escrow_id, escrow.status);
        Self::save_escrow(&env, escrow_id, &escrow);
        if let Some(mut dispute) = env
            .storage()
            .persistent()
            .get::<DataKey, Dispute>(&DataKey::Dispute(escrow_id))
        {
            dispute.resolved = true;
            env.storage()
                .persistent()
                .set(&DataKey::Dispute(escrow_id), &dispute);
        }
        events::emit_settlement_accepted(&env, escrow_id, caller, offer.seller_amount, buyer_amount);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Withdraw an open settlement offer. Only the proposer may call.
    pub fn withdraw_settlement(env: Env, caller: Address, escrow_id: u32) {
        caller.require_auth();
        let key = DataKey3::SettlementOffer(escrow_id);
        let offer: SettlementOffer = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| panic_with_error!(&env, EscrowErrorExt5::NoSettlementOffer));
        if offer.proposer != caller {
            panic_with_error!(&env, EscrowErrorExt5::OnlyProposerCanWithdrawSettlement);
        }
        env.storage().persistent().remove(&key);
    }

    pub fn get_settlement_offer(env: Env, escrow_id: u32) -> Option<SettlementOffer> {
        env.storage()
            .persistent()
            .get(&DataKey3::SettlementOffer(escrow_id))
    }

    // ── #978: Arbiter recusal ─────────────────────────────────────────────────

    /// Assigned arbiter steps away; a replacement is drawn from the arbiter pool.
    /// Resets the dispute timeout clock and does not count as a timeout.
    pub fn recuse_arbiter(env: Env, arbiter: Address, escrow_id: u32, reason_hash: BytesN<32>) {
        Self::require_not_paused(&env);
        arbiter.require_auth();
        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");
        if arbiter != escrow.arbiter {
            panic_with_error!(&env, EscrowErrorExt5::OnlyAssignedArbiterCanRecuse);
        }
        let disputed = escrow.status == EscrowStatus::Disputed
            || escrow.status == EscrowStatus::PartiallyDisputed;
        if !disputed && !Self::is_open_escrow_status(escrow.status) {
            panic_with_error!(&env, EscrowError::EscrowIsNotActive);
        }

        let pool: Vec<Address> = env
            .storage()
            .instance()
            .get(&DataKey::ArbiterPool)
            .unwrap_or(Vec::new(&env));
        let len = pool.len();
        let mut replacement: Option<Address> = None;
        for i in 0..len {
            let candidate = pool.get((escrow_id % len + i) % len).unwrap();
            if candidate != arbiter && candidate != escrow.buyer && candidate != escrow.seller {
                replacement = Some(candidate);
                break;
            }
        }
        let new_arbiter = replacement
            .unwrap_or_else(|| panic_with_error!(&env, EscrowErrorExt5::NoEligibleArbiter));

        escrow.arbiter = new_arbiter.clone();
        Self::save_escrow(&env, escrow_id, &escrow);
        if env
            .storage()
            .persistent()
            .has(&DataKey::DisputeDeadlineStart(escrow_id))
        {
            env.storage().persistent().set(
                &DataKey::DisputeDeadlineStart(escrow_id),
                &Self::escrow_clock(&env, escrow_id),
            );
        }
        events::emit_arbiter_recused(&env, escrow_id, arbiter, new_arbiter, reason_hash);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Get arbiter timeout count for reputation tracking.
    pub fn get_arbiter_timeout_count(env: Env, arbiter: Address) -> u32 {
        env.storage()
            .persistent()
            .get(&DataKey::ArbiterTimeoutCount(arbiter))
            .unwrap_or(0)
    }

    /// Set the protocol-wide default arbiter fee (bps). Admin only.
    /// Fee cap is 1000 bps (10%).
    pub fn set_default_arbiter_fee_bps(env: Env, admin: Address, fee_bps: u32) {
        Self::require_admin(&env, &admin);
        if fee_bps > MAX_ARBITER_FEE_BPS {
            panic_with_error!(&env, EscrowError::ArbiterFeeExceedsMaximum1000Bps);
        }

        env.storage()
            .instance()
            .set(&DataKey::DefaultArbiterFeeBps, &fee_bps);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    pub fn get_default_arbiter_fee_bps(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::DefaultArbiterFeeBps)
            .unwrap_or(0)
    }

    /// Admin sets the keeper reward (bps of escrow.amount) paid out of
    /// `auto_release_expired` to whichever address triggers it. 0 disables
    /// the reward (the full amount then goes to the buyer, as before).
    pub fn set_keeper_reward_bps(env: Env, admin: Address, bps: u32) {
        Self::require_admin(&env, &admin);
        if bps > MAX_KEEPER_REWARD_BPS {
            panic_with_error!(&env, EscrowErrorExt5::KeeperRewardBpsExceedsMaximum);
        }

        env.storage()
            .instance()
            .set(&DataKey3::KeeperRewardBps, &bps);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    pub fn get_keeper_reward_bps(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey3::KeeperRewardBps)
            .unwrap_or(DEFAULT_KEEPER_REWARD_BPS)
    }

    /// Admin sets the maximum upfront advance a buyer may request (bps of escrow amount).
    /// Must be below 10 000 so the escrow always retains a balance after the advance.
    pub fn set_max_advance_bps(env: Env, admin: Address, bps: u32) {
        Self::require_admin(&env, &admin);
        if bps >= 10_000 {
            panic_with_error!(&env, EscrowErrorExt8::AdvanceBpsExceedsMaximum);
        }
        env.storage().instance().set(&DataKey3::MaxAdvanceBps, &bps);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    pub fn get_max_advance_bps(env: Env) -> u32 {
        Self::max_advance_bps(&env)
    }

    fn max_advance_bps(env: &Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey3::MaxAdvanceBps)
            .unwrap_or(DEFAULT_MAX_ADVANCE_BPS)
    }

    /// Create an escrow whose seller may claim an upfront advance on acceptance.
    /// `advance_bps` is the advance as bps of the escrowed amount; 0 means no advance.
    pub fn create_escrow_with_advance(
        env: Env,
        buyer: Address,
        request: EscrowCreateRequest,
        advance_bps: u32,
    ) -> u32 {
        Self::require_not_paused(&env);
        buyer.require_auth();

        if advance_bps > Self::max_advance_bps(&env) {
            panic_with_error!(&env, EscrowErrorExt8::AdvanceBpsExceedsMaximum);
        }

        let escrow_id = Self::create_escrow_core(&env, &buyer, request);
        if advance_bps > 0 {
            env.storage()
                .persistent()
                .set(&DataKey3::EscrowAdvanceBps(escrow_id), &advance_bps);
            env.storage().persistent().extend_ttl(
                &DataKey3::EscrowAdvanceBps(escrow_id),
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );
        }
        escrow_id
    }

    /// Seller accepts the escrow. If the buyer configured an advance, it is released
    /// to the seller now and deducted from `escrow.amount`, so subsequent refunds and
    /// dispute splits only apply to the remaining balance.
    pub fn accept_escrow(env: Env, seller: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        seller.require_auth();

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if escrow.seller != seller {
            panic_with_error!(&env, EscrowErrorExt8::OnlySellerCanAcceptEscrow);
        }
        if !Self::is_open_escrow_status(escrow.status) {
            panic_with_error!(&env, EscrowError::EscrowIsNotActive);
        }
        Self::require_unlocked(&env, &escrow);

        let advance_bps: u32 = env
            .storage()
            .persistent()
            .get(&DataKey3::EscrowAdvanceBps(escrow_id))
            .unwrap_or(0);
        if advance_bps == 0 {
            panic_with_error!(&env, EscrowErrorExt8::NoAdvanceConfigured);
        }
        if env
            .storage()
            .persistent()
            .has(&DataKey3::AdvanceReleased(escrow_id))
        {
            panic_with_error!(&env, EscrowErrorExt8::AdvanceAlreadyReleased);
        }

        let advance = (escrow.amount as u128 * advance_bps as u128 / 10_000) as i128;
        if advance > 0 {
            Self::transfer_to_sellers(&env, &escrow, advance, escrow_id);
        }
        escrow.amount -= advance;

        env.storage()
            .persistent()
            .set(&DataKey3::AdvanceReleased(escrow_id), &advance);
        env.storage().persistent().extend_ttl(
            &DataKey3::AdvanceReleased(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        Self::save_escrow(&env, escrow_id, &escrow);

        events::emit_advance_released(&env, escrow_id, seller, advance, escrow.amount);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Configure oracle address and max accepted price age (seconds). Admin only.
    pub fn set_oracle(env: Env, admin: Address, oracle: Address, max_oracle_age: u64) {
        Self::require_admin(&env, &admin);
        if max_oracle_age == 0 {
            panic_with_error!(&env, EscrowErrorExt::MaxOracleAgeMustBePositive);
        }

        env.storage().instance().set(&DataKey::OracleAddress, &oracle);
        env.storage()
            .instance()
            .set(&DataKey::MaxOracleAge, &max_oracle_age);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    pub fn get_oracle_address(env: Env) -> Address {
        env.storage()
            .instance()
            .get(&DataKey::OracleAddress)
            .expect("Oracle not configured")
    }

    pub fn get_max_oracle_age(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&DataKey::MaxOracleAge)
            .unwrap_or(DEFAULT_MAX_ORACLE_AGE_SECONDS)
    }

    /// Configure insurance token and trigger window in days. Admin only.
    pub fn set_insurance_config(env: Env, admin: Address, token: Address, trigger_days: u64) {
        Self::require_admin(&env, &admin);
        if trigger_days == 0 {
            panic_with_error!(&env, EscrowErrorExt::InsuranceTriggerDaysMustBePositive);
        }

        // Token whitelist validation
        Self::require_token_allowed(&env, &token);

        env.storage().instance().set(&DataKey::InsuranceToken, &token);
        env.storage()
            .instance()
            .set(&DataKey::InsuranceTriggerDays, &trigger_days);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    pub fn get_insurance_pool(env: Env) -> i128 {
        env.storage()
            .instance()
            .get(&DataKey::InsurancePool)
            .unwrap_or(0)
    }

    /// Open contribution flow for the insurance pool.
    pub fn contribute_to_insurance(env: Env, contributor: Address, amount: i128) {
        Self::require_not_paused(&env);
        contributor.require_auth();

        if amount <= 0 {
            panic_with_error!(&env, EscrowErrorExt::InsuranceContributionMustBePositive);
        }

        let token: Address = env
            .storage()
            .instance()
            .get(&DataKey::InsuranceToken)
            .expect("Insurance token not configured");

        let client = token::Client::new(&env, &token);
        client.transfer(&contributor, &env.current_contract_address(), &amount);

        let current_pool: i128 = env
            .storage()
            .instance()
            .get(&DataKey::InsurancePool)
            .unwrap_or(0);
        env.storage()
            .instance()
            .set(&DataKey::InsurancePool, &(current_pool + amount));
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Admin confirms or clears inactivity confirmation for a disputed escrow.
    pub fn confirm_insurance_inactivity(
        env: Env,
        admin: Address,
        escrow_id: u32,
        confirmed: bool,
    ) {
        Self::require_admin(&env, &admin);
        env.storage()
            .persistent()
            .set(&DataKey::InsuranceAdminConfirmed(escrow_id), &confirmed);
        env.storage().persistent().extend_ttl(
            &DataKey::InsuranceAdminConfirmed(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
    }

    /// Claim insurance for unresolved disputes after admin-confirmed inactivity.
    /// The claim amount is capped at 50% of the disputed amount and pool balance.
    pub fn claim_insurance(env: Env, claimant: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        claimant.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if claimant != escrow.buyer && claimant != escrow.seller {
            panic_with_error!(&env, EscrowErrorExt::OnlyBuyerOrSellerCanClaimInsurance);
        }

        if escrow.status != EscrowStatus::Disputed
            && escrow.status != EscrowStatus::PartiallyDisputed
        {
            panic_with_error!(&env, EscrowErrorExt::EscrowIsNotDisputed);
        }

        let dispute: Dispute = env
            .storage()
            .persistent()
            .get(&DataKey::Dispute(escrow_id))
            .expect("Dispute not found");
        if dispute.resolved {
            panic_with_error!(&env, EscrowErrorExt::DisputeAlreadyResolved);
        }

        if env
            .storage()
            .persistent()
            .get::<DataKey, i128>(&DataKey::InsuranceClaimed(escrow_id))
            .unwrap_or(0)
            > 0
        {
            panic_with_error!(&env, EscrowErrorExt::InsuranceAlreadyClaimed);
        }

        let confirmed: bool = env
            .storage()
            .persistent()
            .get(&DataKey::InsuranceAdminConfirmed(escrow_id))
            .unwrap_or(false);
        if !confirmed {
            panic_with_error!(&env, EscrowErrorExt::AdminConfirmationRequired);
        }

        let trigger_days: u64 = env
            .storage()
            .instance()
            .get(&DataKey::InsuranceTriggerDays)
            .unwrap_or(DEFAULT_INSURANCE_TRIGGER_DAYS);
        let trigger_seconds = trigger_days.saturating_mul(24 * 60 * 60);
        let elapsed = env.ledger().timestamp().saturating_sub(dispute.created_at);
        if elapsed < trigger_seconds {
            panic_with_error!(&env, EscrowErrorExt::InsuranceTriggerPeriodNotReached);
        }

        let insurance_token: Address = env
            .storage()
            .instance()
            .get(&DataKey::InsuranceToken)
            .expect("Insurance token not configured");
        if insurance_token != escrow.token {
            panic_with_error!(&env, EscrowErrorExt::EscrowTokenNotCoveredByInsurancePool);
        }

        let max_claim = escrow.amount / 2;
        let pool_balance: i128 = env
            .storage()
            .instance()
            .get(&DataKey::InsurancePool)
            .unwrap_or(0);
        let claim_amount = if pool_balance < max_claim {
            pool_balance
        } else {
            max_claim
        };

        if claim_amount <= 0 {
            panic_with_error!(&env, EscrowErrorExt::InsurancePoolHasInsufficientBalance);
        }

        let token_client = token::Client::new(&env, &insurance_token);
        token_client.transfer(&env.current_contract_address(), &claimant, &claim_amount);

        env.storage()
            .instance()
            .set(&DataKey::InsurancePool, &(pool_balance - claim_amount));
        env.storage()
            .persistent()
            .set(&DataKey::InsuranceClaimed(escrow_id), &claim_amount);
        env.storage().persistent().extend_ttl(
            &DataKey::InsuranceClaimed(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        let claim_record = InsuranceClaimRecord {
            claimant: claimant.clone(),
            amount: claim_amount,
            claimed_at: env.ledger().timestamp(),
        };
        let claim_record_key = DataKey2::InsuranceClaimRecord(escrow_id);
        env.storage().persistent().set(&claim_record_key, &claim_record);
        env.storage().persistent().extend_ttl(
            &claim_record_key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_insurance_claimed(&env, escrow_id, claimant, claim_amount);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Get the insurance claim status for an escrow, if a claim has been recorded.
    pub fn get_insurance_claim_status(env: Env, escrow_id: u32) -> Option<InsuranceClaimRecord> {
        env.storage()
            .persistent()
            .get(&DataKey2::InsuranceClaimRecord(escrow_id))
    }

    /// Set protocol fee in basis points and fee recipient. Admin only.
    /// Max fee is 200 bps (2%).
    pub fn update_protocol_fee(env: Env, admin: Address, fee_bps: u32, fee_recipient: Address) {
        Self::require_admin(&env, &admin);
        if fee_bps > MAX_PROTOCOL_FEE_BPS {
            panic_with_error!(&env, EscrowErrorExt::FeeExceedsMaximum200Bps);
        }
        env.storage()
            .instance()
            .set(&DataKey::ProtocolFeeBps, &fee_bps);
        env.storage()
            .instance()
            .set(&DataKey::FeeRecipient, &fee_recipient);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Get current protocol fee bps and fee recipient.
    pub fn get_protocol_fee(env: Env) -> (u32, Option<Address>) {
        let fee_bps: u32 = env
            .storage()
            .instance()
            .get(&DataKey::ProtocolFeeBps)
            .unwrap_or(0);
        let fee_recipient: Option<Address> = env.storage().instance().get(&DataKey::FeeRecipient);
        (fee_bps, fee_recipient)
    }

    /// #1254: Admin sets (`Some(fee_bps)`) or removes (`None`) a protocol fee override
    /// for `token`. An override replaces the global fee for escrows in that token and
    /// is bounded by the same maximum as `update_protocol_fee`.
    pub fn set_token_protocol_fee_override(
        env: Env,
        admin: Address,
        token: Address,
        fee_bps: Option<u32>,
    ) {
        Self::require_admin(&env, &admin);
        let key = DataKey3::TokenProtocolFeeBps(token);
        match fee_bps {
            Some(bps) => {
                if bps > MAX_PROTOCOL_FEE_BPS {
                    panic_with_error!(&env, EscrowErrorExt::FeeExceedsMaximum200Bps);
                }
                env.storage().instance().set(&key, &bps);
            }
            None => env.storage().instance().remove(&key),
        }
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// #1254: Protocol fee bps charged on escrows in `token`: the token's override if set,
    /// otherwise the global protocol fee.
    pub fn get_protocol_fee_for_token(env: Env, token: Address) -> u32 {
        Self::protocol_fee_bps_for_token(&env, &token)
    }

    /// #1257: Admin sets (or clears with `None`) the reputation registry used to
    /// discount buyers' protocol fees at escrow creation.
    pub fn set_reputation_registry(env: Env, admin: Address, registry: Option<Address>) {
        Self::require_admin(&env, &admin);
        match registry {
            Some(r) => env.storage().instance().set(&DataKey3::ReputationRegistry, &r),
            None => env.storage().instance().remove(&DataKey3::ReputationRegistry),
        }
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    pub fn get_reputation_registry(env: Env) -> Option<Address> {
        env.storage().instance().get(&DataKey3::ReputationRegistry)
    }

    /// #1257: Admin sets the reputation fee discount tiers. An empty list disables
    /// discounts. `min_score` must be within `0..=10_000` and `discount_bps` within
    /// `0..=10_000`.
    pub fn set_rep_fee_discount_tiers(
        env: Env,
        admin: Address,
        tiers: Vec<RepFeeDiscountTier>,
    ) {
        Self::require_admin(&env, &admin);
        for tier in tiers.iter() {
            if tier.min_score > ahjoor_common::reputation::MAX_SCORE || tier.discount_bps > 10_000 {
                panic_with_error!(&env, EscrowErrorExt5::InvalidReputationFeeDiscountTier);
            }
        }
        env.storage()
            .instance()
            .set(&DataKey3::RepFeeDiscountTiers, &tiers);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    pub fn get_rep_fee_discount_tiers(env: Env) -> Vec<RepFeeDiscountTier> {
        env.storage()
            .instance()
            .get(&DataKey3::RepFeeDiscountTiers)
            .unwrap_or(Vec::new(&env))
    }

    /// #1257: Protocol fee discount (bps) locked in for `escrow_id` at creation.
    pub fn get_escrow_fee_discount_bps(env: Env, escrow_id: u32) -> u32 {
        env.storage()
            .persistent()
            .get(&DataKey3::FeeDiscountBps(escrow_id))
            .unwrap_or(0)
    }

    /// Sponsor the protocol fee for `escrow_id`. Transfers the expected fee
    /// (at the current fee rate) from `sponsor` into the contract so the fee is
    /// not deducted from the escrowed amount. An escrow can be sponsored once.
    pub fn sponsor_escrow_fee(env: Env, sponsor: Address, escrow_id: u32) -> i128 {
        Self::require_not_paused(&env);
        sponsor.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if Self::is_terminal_escrow_status(escrow.status) {
            panic_with_error!(&env, EscrowErrorExt5::EscrowNotSponsorable);
        }

        let key = DataKey3::FeeSponsorship(escrow_id);
        if env.storage().persistent().has(&key) {
            panic_with_error!(&env, EscrowErrorExt5::FeeAlreadySponsored);
        }

        let fee_bps = Self::effective_protocol_fee_bps(&env, escrow_id, &escrow.token);
        let amount = (escrow.amount * fee_bps as i128) / 10_000;
        if amount <= 0 {
            panic_with_error!(&env, EscrowErrorExt5::NoProtocolFeeToSponsor);
        }

        let client = token::Client::new(&env, &escrow.token);
        client.transfer(&sponsor, &env.current_contract_address(), &amount);

        let sponsorship = FeeSponsorship {
            sponsor: sponsor.clone(),
            amount,
            escrow_amount: escrow.amount,
            fee_bps,
            sponsored_at: env.ledger().timestamp(),
            settled: false,
        };
        env.storage().persistent().set(&key, &sponsorship);
        env.storage().persistent().extend_ttl(
            &key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_escrow_fee_sponsored(&env, escrow_id, sponsor, amount);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);

        amount
    }

    /// View: fee sponsorship recorded for `escrow_id`, if any.
    pub fn get_fee_sponsorship(env: Env, escrow_id: u32) -> Option<FeeSponsorship> {
        env.storage()
            .persistent()
            .get(&DataKey3::FeeSponsorship(escrow_id))
    }

    /// #1254: Protocol fee bps for `token`: its override if set, otherwise the global fee.
    fn protocol_fee_bps_for_token(env: &Env, token: &Address) -> u32 {
        match env
            .storage()
            .instance()
            .get::<_, u32>(&DataKey3::TokenProtocolFeeBps(token.clone()))
        {
            Some(bps) => bps,
            None => env
                .storage()
                .instance()
                .get(&DataKey::ProtocolFeeBps)
                .unwrap_or(0),
        }
    }

    /// #1257: Protocol fee bps for `escrow_id`, net of its creation-time reputation discount.
    /// #1254: The base fee is the override for the escrow's `token`, if any.
    fn effective_protocol_fee_bps(env: &Env, escrow_id: u32, token: &Address) -> u32 {
        let fee_bps = Self::protocol_fee_bps_for_token(env, token);
        let discount_bps: u32 = env
            .storage()
            .persistent()
            .get(&DataKey3::FeeDiscountBps(escrow_id))
            .unwrap_or(0);
        fee_bps.saturating_sub(discount_bps)
    }

    /// #1257: Discount (bps) for `buyer` from the registry's combined score. Returns 0
    /// (full fee) when no registry or tiers are configured, the registry call fails,
    /// or the buyer has no combined score.
    fn reputation_fee_discount_bps(env: &Env, buyer: &Address) -> u32 {
        let tiers: Vec<RepFeeDiscountTier> = match env
            .storage()
            .instance()
            .get(&DataKey3::RepFeeDiscountTiers)
        {
            Some(t) => t,
            None => return 0,
        };
        if tiers.is_empty() {
            return 0;
        }
        let registry: Address = match env.storage().instance().get(&DataKey3::ReputationRegistry) {
            Some(r) => r,
            None => return 0,
        };
        let client = ahjoor_common::reputation::ReputationRegistryClient::new(env, &registry);
        let score = match client.try_get_reputation(buyer) {
            Ok(Ok(rep)) => match rep.combined_score {
                Some(score) => score,
                None => return 0,
            },
            _ => return 0,
        };
        let mut discount_bps = 0u32;
        for tier in tiers.iter() {
            if score >= tier.min_score && tier.discount_bps > discount_bps {
                discount_bps = tier.discount_bps;
            }
        }
        discount_bps
    }

    fn active_fee_sponsorship(env: &Env, escrow_id: u32) -> Option<FeeSponsorship> {
        env.storage()
            .persistent()
            .get::<DataKey3, FeeSponsorship>(&DataKey3::FeeSponsorship(escrow_id))
            .filter(|s| !s.settled)
    }

    fn mark_sponsorship_settled(env: &Env, escrow_id: u32, mut sponsorship: FeeSponsorship) {
        sponsorship.settled = true;
        let key = DataKey3::FeeSponsorship(escrow_id);
        env.storage().persistent().set(&key, &sponsorship);
        env.storage().persistent().extend_ttl(
            &key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
    }

    /// Pays up to `fee_due` of protocol fee out of the escrow's sponsorship,
    /// accruing it as protocol fees. Any unused sponsorship (e.g. after a fee
    /// decrease) is returned to the sponsor. Returns the amount covered; the
    /// caller falls back to its normal deduction for any shortfall.
    fn consume_fee_sponsorship(env: &Env, escrow_id: u32, token: &Address, fee_due: i128) -> i128 {
        let sponsorship = match Self::active_fee_sponsorship(env, escrow_id) {
            Some(s) => s,
            None => return 0,
        };

        let covered = fee_due.max(0).min(sponsorship.amount);
        let returned = sponsorship.amount - covered;

        if covered > 0 {
            Self::route_protocol_fee(env, escrow_id, token, covered);
        }
        if returned > 0 {
            let client = token::Client::new(env, token);
            client.transfer(&env.current_contract_address(), &sponsorship.sponsor, &returned);
        }

        events::emit_escrow_fee_sponsorship_settled(
            env,
            escrow_id,
            sponsorship.sponsor.clone(),
            covered,
            returned,
        );
        Self::mark_sponsorship_settled(env, escrow_id, sponsorship);
        covered
    }

    /// #1247: Routes `amount` of protocol fee earned on `escrow_id`. With a fee
    /// treasury configured it is transferred there now; otherwise it accrues for
    /// `withdraw_fees`.
    fn route_protocol_fee(env: &Env, escrow_id: u32, token: &Address, amount: i128) {
        let this = env.current_contract_address();
        match env.storage().instance().get::<DataKey3, Address>(&DataKey3::FeeTreasury) {
            Some(treasury) => {
                token::Client::new(env, token).transfer(&this, &treasury, &amount);
                events::emit_protocol_fee_paid(env, escrow_id, amount, treasury);
            }
            None => {
                let mut accrued: i128 = env
                    .storage()
                    .instance()
                    .get(&DataKey2::AccruedFees(token.clone()))
                    .unwrap_or(0);
                accrued = accrued.checked_add(amount).expect("AccruedFees overflow");
                env.storage()
                    .instance()
                    .set(&DataKey2::AccruedFees(token.clone()), &accrued);
                events::emit_protocol_fee_paid(env, escrow_id, amount, this);
            }
        }
    }

    /// Settles a sponsorship on release: the fee at the current rate is taken
    /// from the sponsorship so the seller receives the full amount.
    fn settle_fee_sponsorship_on_release(env: &Env, escrow_id: u32, token: &Address) {
        if let Some(sponsorship) = Self::active_fee_sponsorship(env, escrow_id) {
            let fee_bps = Self::effective_protocol_fee_bps(env, escrow_id, token);
            let fee_due = (sponsorship.escrow_amount * fee_bps as i128) / 10_000;
            Self::consume_fee_sponsorship(env, escrow_id, token, fee_due);
        }
    }

    /// Returns the full sponsored amount to the sponsor when the escrow is
    /// cancelled or fully refunded.
    fn refund_fee_sponsorship(env: &Env, escrow_id: u32, token: &Address) {
        Self::consume_fee_sponsorship(env, escrow_id, token, 0);
    }

    /// #1247: Admin sets (or clears with `None`) the ahjoor-treasury contract that
    /// receives protocol fees. When set, fees are transferred to it at release time
    /// instead of accruing for `withdraw_fees`.
    pub fn set_fee_treasury(env: Env, admin: Address, treasury: Option<Address>) {
        Self::require_not_paused(&env);
        admin.require_auth();
        Self::require_stored_admin(&env, &admin, EscrowErrorExt6::OnlyAdminCanSetFeeTreasury);

        match treasury {
            Some(treasury) => env.storage().instance().set(&DataKey3::FeeTreasury, &treasury),
            None => env.storage().instance().remove(&DataKey3::FeeTreasury),
        }
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// #1247: Get the configured fee treasury, if any.
    pub fn get_fee_treasury(env: Env) -> Option<Address> {
        env.storage().instance().get(&DataKey3::FeeTreasury)
    }

    /// Get accumulated protocol fees for a given token.
    /// Returns the amount of fees accrued and awaiting withdrawal.
    pub fn get_accrued_fees(env: Env, token: Address) -> i128 {
        env.storage()
            .instance()
            .get(&DataKey2::AccruedFees(token))
            .unwrap_or(0)
    }

    /// Withdraw accumulated protocol fees for a given token. Admin only.
    /// Emits a FeesWithdrawn event on success.
    /// Panics if amount is zero, exceeds the accrued balance, or caller is not admin.
    pub fn withdraw_fees(env: Env, admin: Address, amount: i128, token: Address, destination: Address) {
        Self::require_admin(&env, &admin);
        if amount <= 0 {
            panic_with_error!(&env, EscrowErrorExt::WithdrawalAmountMustBePositive);
        }
        let key = DataKey2::AccruedFees(token.clone());
        let mut accrued: i128 = env
            .storage()
            .instance()
            .get(&key)
            .unwrap_or(0);
        if amount > accrued {
            panic_with_error!(&env, EscrowErrorExt::InsufficientAccruedFees);
        }
        accrued = accrued.checked_sub(amount).expect("AccruedFees underflow");
        if accrued == 0 {
            env.storage().instance().remove(&key);
        } else {
            env.storage()
                .instance()
                .set(&key, &accrued);
        }
        let token_client = token::Client::new(&env, &token);
        token_client.transfer(&env.current_contract_address(), &destination, &amount);
        events::emit_fees_withdrawn(&env, amount, destination);
    }

    /// Anyone may trigger release when the escrow's oracle condition is met.
    pub fn check_and_release_escrow(env: Env, escrow_id: u32) {
        Self::require_not_paused(&env);

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if !Self::is_open_escrow_status(escrow.status) {
            panic_with_error!(&env, EscrowError::EscrowIsNotActive);
        }

        let base = escrow
            .extensions
            .release_base
            .clone()
            .expect("No release condition set");
        let quote = escrow
            .extensions
            .release_quote
            .clone()
            .expect("No release condition set");
        let comparison = escrow
            .extensions
            .release_comparison
            .expect("No release condition set");
        let threshold_price = escrow
            .extensions
            .release_threshold_price
            .expect("No release condition set");

        let price_data = Self::get_oracle_price(&env, &base, &quote);
        let condition_met = match comparison {
            ORACLE_COMPARISON_LESS_OR_EQUAL => price_data.price <= threshold_price,
            ORACLE_COMPARISON_GREATER_OR_EQUAL => price_data.price >= threshold_price,
            _ => panic_with_error!(&env, EscrowError::InvalidReleaseComparison),
        };

        if !condition_met {
            panic_with_error!(&env, EscrowErrorExt::ReleaseConditionNotMet);
        }

        Self::transfer_to_sellers(&env, &escrow, escrow.amount, escrow_id);
        Self::settle_fee_sponsorship_on_release(&env, escrow_id, &escrow.token);
        escrow.status = EscrowStatus::Released;
        Self::record_status_history(&env, escrow_id, EscrowStatus::Released);

        Self::save_escrow(&env, escrow_id, &escrow);

        events::emit_oracle_release_triggered(
            &env,
            escrow_id,
            price_data.price,
            base,
            quote,
            comparison,
            threshold_price,
        );
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Auto-release expired escrow (past deadline, undisputed) back to the buyer(s).
    /// Permissionless keeper function — callable by **anyone**, no auth required.
    /// `caller` receives the configured keeper reward (bps of escrow.amount,
    /// via `set_keeper_reward_bps`; 0 by default) carved out of the refund;
    /// the remainder goes to the buyer(s) as before.
    pub fn auto_release_expired(env: Env, escrow_id: u32, caller: Address) {
        Self::require_not_paused(&env);
        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if !Self::is_open_escrow_status(escrow.status) {
            panic_with_error!(&env, EscrowError::EscrowIsNotActive);
        }

        if Self::escrow_clock(&env, escrow_id) <= escrow.deadline {
            panic_with_error!(&env, EscrowErrorExt::EscrowHasNotExpiredYet);
        }

        Self::require_unlocked(&env, &escrow);

        let keeper_reward_bps: u32 = env
            .storage()
            .instance()
            .get(&DataKey3::KeeperRewardBps)
            .unwrap_or(DEFAULT_KEEPER_REWARD_BPS);
        let keeper_reward = (escrow.amount * keeper_reward_bps as i128) / 10_000;
        let refund_amount = escrow.amount - keeper_reward;

        if keeper_reward > 0 {
            let client = token::Client::new(&env, &escrow.token);
            client.transfer(&env.current_contract_address(), &caller, &keeper_reward);
            events::emit_keeper_reward_paid(&env, escrow_id, caller, keeper_reward);
        }

        Self::transfer_to_buyers(&env, &escrow, refund_amount, escrow_id);
        Self::refund_fee_sponsorship(&env, escrow_id, &escrow.token);

        escrow.status = EscrowStatus::Refunded;
        Self::record_status_history(&env, escrow_id, EscrowStatus::Refunded);
        // Burn associated receipt on refund
        Self::burn_receipt_if_exists(&env, escrow_id);

        Self::save_escrow(&env, escrow_id, &escrow);

        events::emit_escrow_refunded(&env, escrow_id, escrow.buyer, refund_amount);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Propose a new deadline for an active escrow.
    /// Only buyer or seller may propose and the proposal requires counterparty acceptance.
    pub fn propose_deadline_extension(
        env: Env,
        caller: Address,
        escrow_id: u32,
        new_deadline: u64,
    ) {
        caller.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if caller != escrow.buyer && caller != escrow.seller {
            panic_with_error!(&env, EscrowErrorExt::OnlyBuyerOrSellerCanProposeDeadlineExtension);
        }

        if escrow.status == EscrowStatus::Disputed || Self::is_terminal_escrow_status(escrow.status)
        {
            panic_with_error!(&env, EscrowErrorExt::CannotExtendDeadlineWhileEscrowIsDisputed);
        }

        if new_deadline <= env.ledger().timestamp() {
            panic_with_error!(&env, EscrowError::InvalidDeadline);
        }

        if new_deadline <= escrow.deadline {
            panic_with_error!(&env, EscrowErrorExt::NewDeadlineMustBeGreaterThanCurrentDeadline);
        }

        let proposal = DeadlineProposal {
            proposer: caller.clone(),
            new_deadline,
            proposed_at: env.ledger().timestamp(),
        };

        env.storage()
            .persistent()
            .set(&DataKey::DeadlineProposal(escrow_id), &proposal);
        env.storage().persistent().extend_ttl(
            &DataKey::DeadlineProposal(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_deadline_extension_proposed(
            &env,
            escrow_id,
            caller,
            proposal.new_deadline,
            proposal.proposed_at,
        );

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Accept a pending deadline extension proposed by the counterparty.
    pub fn accept_deadline_extension(env: Env, caller: Address, escrow_id: u32) {
        caller.require_auth();

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if caller != escrow.buyer && caller != escrow.seller {
            panic_with_error!(&env, EscrowErrorExt::OnlyBuyerOrSellerCanAcceptDeadlineExtension);
        }

        Self::require_not_on_force_majeure_hold(&env, escrow_id);

        if escrow.status == EscrowStatus::Disputed || Self::is_terminal_escrow_status(escrow.status)
        {
            panic_with_error!(&env, EscrowErrorExt::CannotExtendDeadlineWhileEscrowIsDisputed);
        }

        let proposal: DeadlineProposal = env
            .storage()
            .persistent()
            .get(&DataKey::DeadlineProposal(escrow_id))
            .expect("No deadline extension proposal found");

        if caller == proposal.proposer {
            panic_with_error!(&env, EscrowErrorExt::ProposerCannotAcceptTheirOwnDeadlineExtension);
        }

        let now = env.ledger().timestamp();
        if now > proposal.proposed_at + DEADLINE_EXTENSION_PROPOSAL_WINDOW {
            env.storage()
                .persistent()
                .remove(&DataKey::DeadlineProposal(escrow_id));
            panic_with_error!(&env, EscrowErrorExt::DeadlineExtensionProposalHasExpired);
        }

        if proposal.new_deadline <= now {
            env.storage()
                .persistent()
                .remove(&DataKey::DeadlineProposal(escrow_id));
            panic_with_error!(&env, EscrowError::InvalidDeadline);
        }

        if proposal.new_deadline <= escrow.deadline {
            env.storage()
                .persistent()
                .remove(&DataKey::DeadlineProposal(escrow_id));
            panic_with_error!(&env, EscrowErrorExt::NewDeadlineMustBeGreaterThanCurrentDeadline);
        }

        let old_deadline = escrow.deadline;
        escrow.deadline = proposal.new_deadline;

        Self::save_escrow(&env, escrow_id, &escrow);
        env.storage()
            .persistent()
            .remove(&DataKey::DeadlineProposal(escrow_id));

        events::emit_deadline_extended(&env, escrow_id, old_deadline, escrow.deadline);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Propose mutually agreed escrow amendments for amount, deadline, or metadata.
    pub fn propose_amendment(
        env: Env,
        caller: Address,
        escrow_id: u32,
        new_amount: Option<i128>,
        new_deadline: Option<u64>,
        new_metadata_hash: Option<BytesN<32>>,
    ) -> u32 {
        Self::require_not_paused(&env);
        caller.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if caller != escrow.buyer && caller != escrow.seller {
            panic_with_error!(&env, EscrowErrorExt::OnlyBuyerOrSellerCanProposeAmendment);
        }
        if Self::is_terminal_escrow_status(escrow.status) {
            panic_with_error!(&env, EscrowErrorExt2::CannotAmendTerminalEscrow);
        }
        if let Some(deadline) = new_deadline {
            if deadline <= env.ledger().timestamp() {
                panic_with_error!(&env, EscrowError::InvalidDeadline);
            }
        }
        if let Some(amount) = new_amount {
            if amount <= 0 {
                panic_with_error!(&env, EscrowErrorExt2::NewAmountMustBePositive);
            }
        }

        let nonce: u32 = env
            .storage()
            .persistent()
            .get(&DataKey2::AmendmentNonce(escrow_id))
            .unwrap_or(0);
        let next_nonce = nonce.saturating_add(1);
        env.storage()
            .persistent()
            .set(&DataKey2::AmendmentNonce(escrow_id), &next_nonce);

        let now = env.ledger().timestamp();
        let expiry_seconds: u64 = env
            .storage()
            .instance()
            .get(&DataKey2::AmendmentExpirySeconds)
            .unwrap_or(DEFAULT_AMENDMENT_EXPIRY_SECONDS);
        let proposal = AmendmentProposal {
            nonce,
            proposer: caller.clone(),
            new_amount,
            new_deadline,
            new_metadata_hash,
            proposed_at: now,
            expires_at: now + expiry_seconds,
            buyer_signed: caller == escrow.buyer,
            seller_signed: caller == escrow.seller,
        };

        env.storage()
            .persistent()
            .set(&DataKey2::AmendmentProposal(escrow_id), &proposal);
        env.storage().persistent().extend_ttl(
            &DataKey2::AmendmentProposal(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_amendment_proposed(
            &env,
            escrow_id,
            nonce,
            caller,
            proposal.new_amount,
            proposal.new_deadline,
            proposal.new_metadata_hash.clone(),
            proposal.expires_at,
        );

        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        nonce
    }

    /// Sign the pending amendment for an escrow.
    pub fn sign_amendment(env: Env, caller: Address, escrow_id: u32, nonce: u32) {
        Self::require_not_paused(&env);
        caller.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");
        if caller != escrow.buyer && caller != escrow.seller {
            panic_with_error!(&env, EscrowErrorExt2::OnlyBuyerOrSellerCanSignAmendment);
        }

        let key = DataKey2::AmendmentProposal(escrow_id);
        let mut proposal: AmendmentProposal = env
            .storage()
            .persistent()
            .get(&key)
            .expect("No amendment proposal found");
        if proposal.nonce != nonce {
            panic_with_error!(&env, EscrowErrorExt2::AmendmentNonceMismatch);
        }
        if env.ledger().timestamp() > proposal.expires_at {
            env.storage().persistent().remove(&key);
            panic_with_error!(&env, EscrowErrorExt2::AmendmentProposalHasExpired);
        }

        if caller == escrow.buyer {
            proposal.buyer_signed = true;
        } else {
            proposal.seller_signed = true;
        }

        env.storage().persistent().set(&key, &proposal);
        env.storage().persistent().extend_ttl(&key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        events::emit_amendment_signed(&env, escrow_id, nonce, caller);

        if proposal.buyer_signed && proposal.seller_signed {
            Self::apply_amendment(env, escrow_id, nonce);
        }
    }

    /// Cancel a pending amendment proposal before it is applied.
    pub fn cancel_amendment_proposal(env: Env, caller: Address, escrow_id: u32, nonce: u32) {
        Self::require_not_paused(&env);
        caller.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");
        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .unwrap_or(escrow.buyer.clone());
        if caller != escrow.buyer && caller != escrow.seller && caller != stored_admin {
            panic_with_error!(&env, EscrowErrorExt::OnlyBuyerOrSellerCanProposeAmendment);
        }

        let key = DataKey2::AmendmentProposal(escrow_id);
        let proposal: AmendmentProposal = env
            .storage()
            .persistent()
            .get(&key)
            .expect("No amendment proposal found");
        if proposal.nonce != nonce {
            panic_with_error!(&env, EscrowErrorExt2::AmendmentNonceMismatch);
        }
        if Self::is_terminal_escrow_status(escrow.status) {
            panic_with_error!(&env, EscrowErrorExt2::CannotAmendTerminalEscrow);
        }

        env.storage().persistent().remove(&key);
        events::emit_amendment_cancelled(&env, escrow_id, nonce, caller);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Apply a fully signed amendment to an escrow.
    pub fn apply_amendment(env: Env, escrow_id: u32, nonce: u32) {
        Self::require_not_paused(&env);

        let key = DataKey2::AmendmentProposal(escrow_id);
        let proposal: AmendmentProposal = env
            .storage()
            .persistent()
            .get(&key)
            .expect("No amendment proposal found");
        if proposal.nonce != nonce {
            panic_with_error!(&env, EscrowErrorExt2::AmendmentNonceMismatch);
        }
        if !proposal.buyer_signed || !proposal.seller_signed {
            panic_with_error!(&env, EscrowErrorExt2::AmendmentRequiresBuyerAndSellerSignatures);
        }
        let now = env.ledger().timestamp();
        if now > proposal.expires_at {
            env.storage().persistent().remove(&key);
            panic_with_error!(&env, EscrowErrorExt2::AmendmentProposalHasExpired);
        }
        if let Some(deadline) = proposal.new_deadline {
            if deadline <= now {
                panic_with_error!(&env, EscrowError::InvalidDeadline);
            }
            Self::require_not_on_force_majeure_hold(&env, escrow_id);
        }

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");
        if Self::is_terminal_escrow_status(escrow.status) {
            panic_with_error!(&env, EscrowErrorExt2::CannotAmendTerminalEscrow);
        }

        let old_amount = escrow.amount;
        let old_deadline = escrow.deadline;
        let old_metadata_hash = escrow.metadata_hash.clone();

        if let Some(new_amount) = proposal.new_amount {
            if new_amount <= 0 {
                panic_with_error!(&env, EscrowErrorExt2::NewAmountMustBePositive);
            }
            let token_client = token::Client::new(&env, &escrow.token);
            if new_amount > escrow.amount {
                let delta = new_amount - escrow.amount;
                token_client.transfer(&escrow.buyer, &env.current_contract_address(), &delta);
            } else if new_amount < escrow.amount {
                let delta = escrow.amount - new_amount;
                Self::transfer_to_buyers(&env, &escrow, delta, escrow_id);
            }
            escrow.amount = new_amount;
        }
        if let Some(new_deadline) = proposal.new_deadline {
            escrow.deadline = new_deadline;
        }
        if proposal.new_metadata_hash.is_some() {
            escrow.metadata_hash = proposal.new_metadata_hash.clone();
        }

        Self::save_escrow(&env, escrow_id, &escrow);
        env.storage().persistent().remove(&key);

        events::emit_amendment_applied(
            &env,
            escrow_id,
            nonce,
            old_amount,
            escrow.amount,
            old_deadline,
            escrow.deadline,
            old_metadata_hash,
            escrow.metadata_hash,
        );

        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Get escrow details
    pub fn get_escrow(env: Env, escrow_id: u32) -> Escrow {
        env.storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found")
    }

    /// Aggregate read of an escrow and its optional sub-records in one call.
    /// Absent features are returned as `None` (or an empty history) instead of
    /// panicking. Values match the individual getters they mirror.
    pub fn get_escrow_details(env: Env, escrow_id: u32) -> EscrowDetails {
        let escrow = Self::get_escrow(env.clone(), escrow_id);
        let status_history = Self::get_escrow_status_history(env.clone(), escrow_id);
        let dispute = env.storage().persistent().get(&DataKey::Dispute(escrow_id));
        let milestones = env
            .storage()
            .persistent()
            .get::<_, Vec<Milestone>>(&DataKey::EscrowMilestones(escrow_id));
        let inspector_report = Self::get_inspector_report(env.clone(), escrow_id);
        let release_schedule = Some(Self::get_release_schedule(env.clone(), escrow_id))
            .filter(|schedule| !schedule.is_empty());
        let settlement_offer = Self::get_settlement_offer(env.clone(), escrow_id);
        EscrowDetails {
            escrow,
            status_history,
            dispute,
            milestones,
            inspector_report,
            release_schedule,
            settlement_offer,
        }
    }

    /// #719: Get a multi-buyer escrow's participant list, per-buyer
    /// contribution shares, and the buyers who have already approved
    /// release. Returns empty collections for an escrow that was not
    /// created via `create_multi_buyer_escrow`.
    pub fn get_multi_buyer_details(
        env: Env,
        escrow_id: u32,
    ) -> (Vec<Address>, Map<Address, i128>, Vec<Address>) {
        let buyers: Vec<Address> = env
            .storage()
            .persistent()
            .get(&DataKey2::MultiBuyerList(escrow_id))
            .unwrap_or(Vec::new(&env));
        let shares: Map<Address, i128> = env
            .storage()
            .persistent()
            .get(&DataKey2::BuyerShares(escrow_id))
            .unwrap_or(Map::new(&env));
        let approvals: Vec<Address> = env
            .storage()
            .persistent()
            .get(&DataKey2::MultiBuyerReleaseApprovals(escrow_id))
            .unwrap_or(Vec::new(&env));
        (buyers, shares, approvals)
    }

    /// #574: Get the bounded status-transition history for an escrow, oldest first.
    pub fn get_escrow_status_history(env: Env, escrow_id: u32) -> Vec<(EscrowStatus, u64)> {
        env.storage()
            .persistent()
            .get(&DataKey2::EscrowStatusHistory(escrow_id))
            .unwrap_or(Vec::new(&env))
    }

    /// #578: Get the count of escrows currently in a disputed state (Disputed, PartiallyDisputed, AwaitingBuyerVetoDecision).
    /// Returns the running counter maintained by the contract.
    pub fn get_active_dispute_count(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey2::ActiveDisputeCount)
            .unwrap_or(0)
    }

    /// Get list of sellers for an escrow (#317)
    pub fn get_escrow_sellers(env: Env, escrow_id: u32) -> Vec<(Address, u32)> {
        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");
        escrow.sellers
    }

    /// Buyer tops up an active or awaiting inspection escrow
    pub fn top_up_escrow(env: Env, buyer: Address, escrow_id: u32, additional_amount: i128) {
        Self::require_not_paused(&env);
        buyer.require_auth();

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if buyer != escrow.buyer {
            panic_with_error!(&env, EscrowErrorExt2::OnlyBuyerCanTopUpEscrow);
        }

        // Check status is Active or AwaitingInspection
        if escrow.status != EscrowStatus::Active && escrow.status != EscrowStatus::AwaitingInspection {
            panic_with_error!(&env, EscrowErrorExt2::EscrowIsNotActiveOrAwaitingInspection);
        }

        if additional_amount <= 0 {
            panic_with_error!(&env, EscrowErrorExt2::AdditionalAmountMustBePositive);
        }

        let max_topup_multiplier: u32 = env
            .storage()
            .instance()
            .get(&DataKey::MaxTopupMultiplier)
            .unwrap_or(DEFAULT_MAX_TOPUP_MULTIPLIER);
        let max_total = escrow.original_amount * (max_topup_multiplier as i128);
        let new_total = escrow.amount + additional_amount;

        if new_total > max_total {
            panic_with_error!(&env, EscrowErrorExt2::TopUpLimitExceeded);
        }

        // Transfer tokens
        let token_client = token::Client::new(&env, &escrow.token);
        token_client.transfer(&buyer, &env.current_contract_address(), &additional_amount);

        // Update escrow
        escrow.amount = new_total;
        let topup_entry = TopUpEntry {
            amount: additional_amount,
            timestamp: env.ledger().timestamp(),
            cumulative_total: new_total,
        };
        escrow.top_up_history.push_back(topup_entry);
        escrow.top_up_acknowledged = false;

        // Save and extend TTL
        Self::save_escrow(&env, escrow_id, &escrow);

        // #797: First principal deposit marks the escrow funded.
        env.storage()
            .persistent()
            .set(&DataKey3::PrincipalFunded(escrow_id), &true);

        // #800: Emit WorkAuthorized exactly once when threshold is crossed.
        Self::maybe_authorize_work(&env, escrow_id, new_total);

        // Emit event
        events::emit_escrow_topped_up(&env, escrow_id, additional_amount, new_total, buyer);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Seller acknowledges the top-up
    pub fn acknowledge_topup(env: Env, seller: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        seller.require_auth();

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if seller != escrow.seller {
            panic_with_error!(&env, EscrowErrorExt2::OnlySellerCanAcknowledgeTopUp);
        }

        escrow.top_up_acknowledged = true;

        // Save and extend TTL
        Self::save_escrow(&env, escrow_id, &escrow);

        // Emit event
        events::emit_top_up_acknowledged(&env, escrow_id, seller, escrow.amount);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Seller requests partial release of escrowed funds
    pub fn request_partial_release(
        env: Env,
        seller: Address,
        escrow_id: u32,
        amount: i128,
        justification_hash: BytesN<32>,
    ) {
        Self::require_not_paused(&env);
        seller.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if seller != escrow.seller {
            panic_with_error!(&env, EscrowErrorExt2::OnlySellerCanRequestPartialRelease);
        }

        if escrow.status != EscrowStatus::Active {
            panic_with_error!(&env, EscrowErrorExt2::PartialReleaseOnlyAllowedActiveEscrow);
        }

        if amount <= 0 {
            panic_with_error!(&env, EscrowErrorExt2::PartialReleaseAmountMustBePositive);
        }

        if amount > escrow.amount {
            panic_with_error!(&env, EscrowErrorExt2::PartialReleaseAmountCannotExceedEscrowAmount);
        }

        // Check if there's already a pending request
        if env.storage().persistent().has(&DataKey::PendingPartialRelease(escrow_id)) {
            panic_with_error!(&env, EscrowErrorExt2::RequestAlreadyPending);
        }

        // Get next request ID
        let mut request_counter: u64 = env
            .storage()
            .persistent()
            .get(&DataKey::PartialReleaseCounter(escrow_id))
            .unwrap_or(0);
        request_counter += 1;
        env.storage()
            .persistent()
            .set(&DataKey::PartialReleaseCounter(escrow_id), &request_counter);

        // Get response deadline
        let response_deadline_seconds: u64 = env
            .storage()
            .instance()
            .get(&DataKey::PartialReleaseResponseDeadline)
            .unwrap_or(DEFAULT_PARTIAL_RELEASE_RESPONSE_DEADLINE);
        let now = env.ledger().timestamp();
        let response_deadline = now + response_deadline_seconds;

        // Create request
        let request = PartialReleaseRequest {
            request_id: request_counter,
            amount,
            justification_hash,
            created_at: now,
            response_deadline,
        };

        // Store request
        env.storage()
            .persistent()
            .set(&DataKey::PendingPartialRelease(escrow_id), &request);
        env.storage().persistent().extend_ttl(
            &DataKey::PendingPartialRelease(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        env.storage().persistent().extend_ttl(
            &DataKey::PartialReleaseCounter(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        // Emit event
        events::emit_partial_release_requested(&env, escrow_id, request_counter, seller, amount);
    }

    /// Buyer approves partial release request
    pub fn approve_partial_release(env: Env, buyer: Address, escrow_id: u32, request_id: u64) {
        Self::require_not_paused(&env);
        buyer.require_auth();

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if buyer != escrow.buyer {
            panic_with_error!(&env, EscrowErrorExt2::OnlyBuyerCanApprovePartialRelease);
        }

        // Get pending request
        let request: PartialReleaseRequest = env
            .storage()
            .persistent()
            .get(&DataKey::PendingPartialRelease(escrow_id))
            .expect("No pending partial release request");

        if request.request_id != request_id {
            panic_with_error!(&env, EscrowErrorExt2::InvalidRequestID);
        }

        // Transfer funds
        Self::transfer_to_sellers(&env, &escrow, request.amount, escrow_id);

        // Reduce escrow amount
        escrow.amount -= request.amount;

        // Save escrow
        Self::save_escrow(&env, escrow_id, &escrow);

        // Remove pending request
        env.storage()
            .persistent()
            .remove(&DataKey::PendingPartialRelease(escrow_id));

        // Emit event
        events::emit_partial_release_approved(&env, escrow_id, request_id, request.amount);
    }

    /// Delegate seller's share to another address before release (#317)
    pub fn delegate_escrow_share(
        env: Env,
        seller: Address,
        escrow_id: u32,
        delegate: Address,
    ) {
        Self::require_not_paused(&env);
        seller.require_auth();

        if seller == delegate {
            panic_with_error!(&env, EscrowErrorExt2::DelegateMustBeDifferentFromSeller);
        }

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        // Verify seller is part of this escrow
        let mut is_seller = false;
        for (addr, _) in escrow.sellers.iter() {
            if addr == seller {
                is_seller = true;
                break;
            }
        }
        if !is_seller {
            panic_with_error!(&env, EscrowErrorExt2::SellerNotPartOfEscrow);
        }

        // Only allow delegation before release
        if !Self::is_open_escrow_status(escrow.status) {
            panic_with_error!(&env, EscrowErrorExt2::CanOnlyDelegateBeforeEscrowIsReleased);
        }

        env.storage()
            .persistent()
            .set(&DataKey2::SellerShareDelegate(escrow_id, seller.clone()), &delegate);
        env.storage().persistent().extend_ttl(
            &DataKey2::SellerShareDelegate(escrow_id, seller.clone()),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
    }

    /// Buyer rejects partial release request
    pub fn reject_partial_release(
        env: Env,
        buyer: Address,
        escrow_id: u32,
        request_id: u64,
        reason_hash: BytesN<32>,
    ) {
        Self::require_not_paused(&env);
        buyer.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if buyer != escrow.buyer {
            panic_with_error!(&env, EscrowErrorExt2::OnlyBuyerCanRejectPartialRelease);
        }

        // Get pending request
        let request: PartialReleaseRequest = env
            .storage()
            .persistent()
            .get(&DataKey::PendingPartialRelease(escrow_id))
            .expect("No pending partial release request");

        if request.request_id != request_id {
            panic_with_error!(&env, EscrowErrorExt2::InvalidRequestID);
        }

        // Remove pending request
        env.storage()
            .persistent()
            .remove(&DataKey::PendingPartialRelease(escrow_id));

        // Emit event
        events::emit_partial_release_rejected(&env, escrow_id, request_id);
    }

    /// Seller escalates to dispute if buyer doesn't respond within deadline
    pub fn escalate_partial_release_dispute(env: Env, seller: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        seller.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if seller != escrow.seller {
            panic_with_error!(&env, EscrowErrorExt2::OnlySellerCanEscalatePartialRelease);
        }

        // Get pending request
        let request: PartialReleaseRequest = env
            .storage()
            .persistent()
            .get(&DataKey::PendingPartialRelease(escrow_id))
            .expect("No pending partial release request");

        // Check if deadline passed
        let now = env.ledger().timestamp();
        if now < request.response_deadline {
            panic_with_error!(&env, EscrowErrorExt2::ResponseDeadlineNotYetPassed);
        }

        // Remove pending request
        env.storage()
            .persistent()
            .remove(&DataKey::PendingPartialRelease(escrow_id));

        // Escalate to full dispute
        let mut escrow_mut = escrow;
        let old_status = escrow_mut.status;
        escrow_mut.status = EscrowStatus::Disputed;
        
        // #578: Update active dispute count
        Self::update_dispute_count(&env, &escrow_mut.buyer, old_status, EscrowStatus::Disputed);
        
        Self::record_status_history(&env, escrow_id, EscrowStatus::Disputed);

        Self::save_escrow(&env, escrow_id, &escrow_mut);

        // Create a dispute record (using existing Dispute struct)
        let dispute = Dispute {
            escrow_id,
            reason: String::from_str(&env, "Partial release escalation"),
            created_at: now,
            resolved: false,
            dispute_amount: escrow_mut.amount,
            timeout_seconds: None,
        };
        env.storage()
            .persistent()
            .set(&DataKey::Dispute(escrow_id), &dispute);
        env.storage().persistent().extend_ttl(
            &DataKey::Dispute(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
    }

    /// Buyer requests a revision before releasing funds.
    /// Bounded by max_revision_requests to prevent abuse.
    pub fn request_revision(
        env: Env,
        buyer: Address,
        escrow_id: u32,
        revision_notes_hash: BytesN<32>,
    ) {
        Self::require_not_paused(&env);
        buyer.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if buyer != escrow.buyer {
            panic_with_error!(&env, EscrowErrorExt5::OnlyBuyerCanRequestRevision);
        }

        if escrow.status != EscrowStatus::Active {
            panic_with_error!(&env, EscrowErrorExt5::RevisionRequestOnlyAllowedActiveEscrow);
        }

        // Check if there's already a pending request
        if env
            .storage()
            .persistent()
            .has(&DataKey3::PendingRevisionRequest(escrow_id))
        {
            panic_with_error!(&env, EscrowErrorExt2::RequestAlreadyPending);
        }

        // Get or initialize revision counter
        let counter: u32 = env
            .storage()
            .persistent()
            .get(&DataKey3::RevisionRequestCounter(escrow_id))
            .unwrap_or(0);

        // Get max revision requests (default to 3 if not set)
        let max_requests: u32 = env
            .storage()
            .instance()
            .get(&DataKey3::MaxRevisionRequests(escrow_id))
            .unwrap_or(3);

        if counter >= max_requests {
            panic_with_error!(&env, EscrowErrorExt5::MaximumRevisionRequestsReached);
        }

        // Get response deadline (default to 7 days if not set)
        let response_deadline_seconds: u64 = env
            .storage()
            .instance()
            .get(&DataKey3::RevisionResponseDeadline)
            .unwrap_or(7 * 24 * 60 * 60);

        let now = env.ledger().timestamp();
        let request = RevisionRequest {
            request_id: counter + 1,
            requested_by: buyer.clone(),
            revision_notes_hash,
            created_at: now,
            response_deadline: now + response_deadline_seconds,
        };

        // Store the request
        env.storage()
            .persistent()
            .set(&DataKey3::PendingRevisionRequest(escrow_id), &request);
        env.storage().persistent().extend_ttl(
            &DataKey3::PendingRevisionRequest(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        // Increment counter
        env.storage()
            .persistent()
            .set(&DataKey3::RevisionRequestCounter(escrow_id), &(counter + 1));
        env.storage().persistent().extend_ttl(
            &DataKey3::RevisionRequestCounter(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_revision_requested(&env, escrow_id, counter + 1, buyer);
    }

    /// Seller acknowledges the revision request and commits to making changes.
    pub fn acknowledge_revision(env: Env, seller: Address, escrow_id: u32, request_id: u32) {
        Self::require_not_paused(&env);
        seller.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if seller != escrow.seller {
            panic_with_error!(&env, EscrowErrorExt5::OnlySellerCanAcknowledgeRevision);
        }

        // Get pending request
        let request: RevisionRequest = env
            .storage()
            .persistent()
            .get(&DataKey3::PendingRevisionRequest(escrow_id))
            .unwrap_or_else(|| panic_with_error!(&env, EscrowErrorExt5::NoPendingRevisionRequest));

        if request.request_id != request_id {
            panic_with_error!(&env, EscrowErrorExt5::InvalidRevisionRequestID);
        }

        // Remove pending request
        env.storage()
            .persistent()
            .remove(&DataKey3::PendingRevisionRequest(escrow_id));

        events::emit_revision_acknowledged(&env, escrow_id, request_id, seller);
    }

    /// Buyer rejects revision (can escalate to dispute if needed).
    pub fn reject_revision(
        env: Env,
        buyer: Address,
        escrow_id: u32,
        request_id: u32,
        reason_hash: BytesN<32>,
    ) {
        Self::require_not_paused(&env);
        buyer.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if buyer != escrow.buyer {
            panic_with_error!(&env, EscrowErrorExt5::OnlyBuyerCanRequestRevision);
        }

        // Get pending request
        let request: RevisionRequest = env
            .storage()
            .persistent()
            .get(&DataKey3::PendingRevisionRequest(escrow_id))
            .unwrap_or_else(|| panic_with_error!(&env, EscrowErrorExt5::NoPendingRevisionRequest));

        if request.request_id != request_id {
            panic_with_error!(&env, EscrowErrorExt5::InvalidRevisionRequestID);
        }

        // Remove pending request
        env.storage()
            .persistent()
            .remove(&DataKey3::PendingRevisionRequest(escrow_id));

        events::emit_revision_rejected(&env, escrow_id, request_id, reason_hash);
    }

    /// Escalate revision request to dispute if seller doesn't respond within deadline.
    pub fn escalate_revision_to_dispute(env: Env, buyer: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        buyer.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if buyer != escrow.buyer {
            panic_with_error!(&env, EscrowErrorExt5::OnlyBuyerCanRequestRevision);
        }

        // Get pending request
        let request: RevisionRequest = env
            .storage()
            .persistent()
            .get(&DataKey3::PendingRevisionRequest(escrow_id))
            .unwrap_or_else(|| panic_with_error!(&env, EscrowErrorExt5::NoPendingRevisionRequest));

        // Check if deadline passed
        let now = env.ledger().timestamp();
        if now < request.response_deadline {
            panic_with_error!(&env, EscrowErrorExt5::RevisionResponseDeadlineNotPassed);
        }

        // Remove pending request
        env.storage()
            .persistent()
            .remove(&DataKey3::PendingRevisionRequest(escrow_id));

        // Escalate to dispute
        let mut escrow_mut = escrow;
        let old_status = escrow_mut.status;
        escrow_mut.status = EscrowStatus::Disputed;

        Self::update_dispute_count(&env, &escrow_mut.buyer, old_status, EscrowStatus::Disputed);
        Self::record_status_history(&env, escrow_id, EscrowStatus::Disputed);

        Self::save_escrow(&env, escrow_id, &escrow_mut);

        // Create a dispute record
        let dispute = Dispute {
            escrow_id,
            reason: String::from_str(&env, "Revision request escalation"),
            created_at: now,
            resolved: false,
            dispute_amount: escrow_mut.amount,
            timeout_seconds: None,
        };
        env.storage()
            .persistent()
            .set(&DataKey::Dispute(escrow_id), &dispute);
        env.storage().persistent().extend_ttl(
            &DataKey::Dispute(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_revision_escalated_to_dispute(&env, escrow_id, request.request_id);
    }

    /// Get pending revision request for an escrow.
    pub fn get_revision_request(env: Env, escrow_id: u32) -> Option<RevisionRequest> {
        env.storage()
            .persistent()
            .get(&DataKey3::PendingRevisionRequest(escrow_id))
    }

    /// Admin function to set maximum allowed revision requests per escrow.
    pub fn set_max_revision_requests(env: Env, admin: Address, escrow_id: u32, max_requests: u32) {
        Self::require_admin(&env, &admin);

        env.storage()
            .instance()
            .set(&DataKey3::MaxRevisionRequests(escrow_id), &max_requests);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Admin function to set default revision response deadline.
    pub fn set_revision_response_deadline(env: Env, admin: Address, deadline_seconds: u64) {
        Self::require_admin(&env, &admin);

        if deadline_seconds == 0 {
            panic_with_error!(&env, EscrowErrorExt::DeadlineMustBePositive);
        }

        env.storage()
            .instance()
            .set(&DataKey3::RevisionResponseDeadline, &deadline_seconds);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Get revision request counter for an escrow.
    pub fn get_revision_count(env: Env, escrow_id: u32) -> u32 {
        env.storage()
            .persistent()
            .get(&DataKey3::RevisionRequestCounter(escrow_id))
            .unwrap_or(0)
    }

    /// Transfer buyer role in an active escrow to a new address.
    pub fn transfer_buyer_role(
        env: Env,
        current_buyer: Address,
        escrow_id: u32,
        new_buyer: Address,
    ) {
        Self::require_not_paused(&env);
        current_buyer.require_auth();

        if current_buyer == new_buyer {
            panic_with_error!(&env, EscrowErrorExt2::NewBuyerMustBeDifferentFromCurrentBuyer);
        }

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if escrow.status != EscrowStatus::Active {
            panic_with_error!(&env, EscrowErrorExt2::BuyerTransferOnlyAllowedActiveEscrows);
        }

        if escrow.buyer != current_buyer {
            panic_with_error!(&env, EscrowErrorExt2::OnlyCurrentBuyerCanTransferBuyerRole);
        }

        let old_buyer = escrow.buyer.clone();
        escrow.buyer = new_buyer.clone();

        Self::save_escrow(&env, escrow_id, &escrow);

        events::emit_buyer_role_transferred(&env, escrow_id, old_buyer, new_buyer);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Update metadata hash for an escrow. Requires auth from buyer or seller.
    pub fn update_metadata(
        env: Env,
        caller: Address,
        escrow_id: u32,
        new_hash: BytesN<32>,
    ) {
        caller.require_auth();

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if caller != escrow.buyer && caller != escrow.seller {
            panic_with_error!(&env, EscrowErrorExt2::OnlyBuyerOrSellerCanUpdateMetadata);
        }

        // #150: Track buyer activity
        if caller == escrow.buyer {
            Self::update_last_buyer_action(&env, &escrow);
        }

        escrow.metadata_hash = Some(new_hash.clone());
        Self::save_escrow(&env, escrow_id, &escrow);

        env.storage().persistent().set(
            &DataKey::EscrowMetadata(escrow_id),
            &(new_hash.clone(), env.ledger().timestamp()),
        );
        env.storage().persistent().extend_ttl(
            &DataKey::EscrowMetadata(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        env.storage().persistent().extend_ttl(
            &DataKey::Escrow(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_escrow_metadata_updated(&env, escrow_id, new_hash, caller);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Get the latest metadata hash for an escrow.
    pub fn get_metadata_hash(env: Env, escrow_id: u32) -> Option<BytesN<32>> {
        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");
        escrow.metadata_hash
    }

    /// Get dispute details
    pub fn get_dispute(env: Env, escrow_id: u32) -> Dispute {
        env.storage()
            .persistent()
            .get(&DataKey::Dispute(escrow_id))
            .expect("No dispute found for this escrow")
    }

    /// Get escrow counter
    pub fn get_escrow_counter(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::EscrowCounter)
            .unwrap_or(0)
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
            panic_with_error!(&env, EscrowErrorExt2::OnlyAdminCanUpgradeContract);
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
            panic_with_error!(&env, EscrowErrorExt2::OnlyAdminCanMigrateContract);
        }

        let version = Self::get_or_init_version(&env);
        if env
            .storage()
            .instance()
            .get(&DataKey::MigrationCompleted(version))
            .unwrap_or(false)
        {
            panic_with_error!(&env, EscrowErrorExt2::MigrationAlreadyCompletedVersion);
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

    // ─── #215: Time-Locked Escrow Release ────────────────────────────────────

    pub fn create_timelocked_escrow(
        env: Env,
        buyer: Address,
        arbiter: Address,
        amount: i128,
        token: Address,
        deadline: u64,
        unlock_at: u64,
        beneficiary: Address,
        metadata_hash: Option<BytesN<32>>,
    ) -> u32 {
        Self::require_not_paused(&env);
        buyer.require_auth();
        if unlock_at <= env.ledger().timestamp() { panic_with_error!(&env, EscrowErrorExt2::UnlockAtMustBeFuture); }
        let request = EscrowCreateRequest {
            seller: beneficiary.clone(),
            arbiter,
            amount,
            token,
            deadline,
            metadata_hash,
            sellers: Vec::new(&env),
            auto_renew: false,
            renewal_count: 0,
            buyer_inactivity_secs: 0,
            min_lock_until: Some(unlock_at),
            release_base: None,
            release_quote: None,
            release_comparison: None,
            release_threshold_price: None,
            arbiter_fee_bps: None,
            dispute_default_winner: None,
            auto_renew_max_renewals: None,

            auto_renew_interval_ledgers: None,
        };
        let escrow_id = Self::create_escrow_core(&env, &buyer, request);
        let lock_data = TimeLockData { unlock_at, beneficiary: beneficiary.clone(), claimed: false };
        env.storage().persistent().set(&DataKey::TimeLockData(escrow_id), &lock_data);
        env.storage().persistent().extend_ttl(&DataKey::TimeLockData(escrow_id), PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        events::emit_timelocked_escrow_created(&env, escrow_id, unlock_at, beneficiary);
        escrow_id
    }

    pub fn claim_timelocked(env: Env, beneficiary: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        beneficiary.require_auth();
        let mut lock_data: TimeLockData = env.storage().persistent().get(&DataKey::TimeLockData(escrow_id)).expect("Not a time-locked escrow");
        if lock_data.claimed { panic_with_error!(&env, EscrowErrorExt2::AlreadyClaimed); }
        if beneficiary != lock_data.beneficiary { panic_with_error!(&env, EscrowErrorExt2::OnlyBeneficiaryCanClaim); }
        if env.ledger().timestamp() < lock_data.unlock_at { panic_with_error!(&env, EscrowErrorExt2::UnlockTimeHasNotPassed); }
        let escrow: Escrow = env.storage().persistent().get(&DataKey::Escrow(escrow_id)).expect("Escrow not found");
        if escrow.status != EscrowStatus::Active { panic_with_error!(&env, EscrowErrorExt2::EscrowNotActive); }
        let client = token::Client::new(&env, &escrow.token);
        client.transfer(&env.current_contract_address(), &beneficiary, &escrow.amount);
        let mut e = escrow.clone();
        e.status = EscrowStatus::Released;
        Self::record_status_history(&env, escrow_id, EscrowStatus::Released);
        Self::save_escrow(&env, escrow_id, &e);
        lock_data.claimed = true;
        env.storage().persistent().set(&DataKey::TimeLockData(escrow_id), &lock_data);
        events::emit_timelocked_funds_claimed(&env, escrow_id, beneficiary, escrow.amount);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    pub fn cancel_timelocked(env: Env, buyer: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        buyer.require_auth();
        let lock_data: TimeLockData = env.storage().persistent().get(&DataKey::TimeLockData(escrow_id)).expect("Not a time-locked escrow");
        if lock_data.claimed { panic_with_error!(&env, EscrowErrorExt2::AlreadyClaimed); }
        if env.ledger().timestamp() >= lock_data.unlock_at { panic_with_error!(&env, EscrowErrorExt2::PastUnlockTimeUseClaimTimelocked); }
        let mut escrow: Escrow = env.storage().persistent().get(&DataKey::Escrow(escrow_id)).expect("Escrow not found");
        if escrow.buyer != buyer { panic_with_error!(&env, EscrowErrorExt2::OnlyBuyerCanCancel); }
        if escrow.status == EscrowStatus::Disputed || escrow.status == EscrowStatus::PartiallyDisputed { panic_with_error!(&env, EscrowErrorExt2::DisputeActive); }
        if escrow.status != EscrowStatus::Active { panic_with_error!(&env, EscrowErrorExt2::EscrowNotActive); }
        Self::transfer_to_buyers(&env, &escrow, escrow.amount, escrow_id);
        Self::refund_fee_sponsorship(&env, escrow_id, &escrow.token);
        escrow.status = EscrowStatus::Refunded;
        Self::record_status_history(&env, escrow_id, EscrowStatus::Refunded);
        Self::save_escrow(&env, escrow_id, &escrow);
        events::emit_timelocked_escrow_cancelled(&env, escrow_id, buyer);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    pub fn get_timelock_data(env: Env, escrow_id: u32) -> Option<TimeLockData> {
        env.storage().persistent().get(&DataKey::TimeLockData(escrow_id))
    }

    /// #650: Returns the pending cancellation request for an escrow, if one exists.
    /// 
    /// Allows the counterparty to inspect the cancellation reason and response deadline
    /// before accepting, rejecting, or letting it expire.
    /// Returns None once the request is accepted, rejected, or expired.
    pub fn get_cancellation_request(env: Env, escrow_id: u32) -> Option<CancellationRequest> {
        env.storage()
            .persistent()
            .get(&DataKey::CancellationRequest(escrow_id))
    }

    // --- Token Whitelist Integration ---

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
            panic_with_error!(&env, EscrowErrorExt2::OnlyAdminCanSetTokenWhitelistContract);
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

    /// Check if a token is allowed via the whitelist contract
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

    /// #1248: Admin sets the DEX router used to swap release payouts.
    pub fn set_swap_router(env: Env, admin: Address, router: Address) {
        Self::require_not_paused(&env);
        admin.require_auth();
        Self::require_stored_admin(&env, &admin, EscrowErrorExt6::OnlyAdminCanSetSwapRouter);

        env.storage().instance().set(&DataKey3::SwapRouter, &router);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// #1248: Get the configured swap router.
    pub fn get_swap_router(env: Env) -> Option<Address> {
        env.storage().instance().get(&DataKey3::SwapRouter)
    }

    /// #1248: Admin sets the max slippage (bps) tolerated on release swaps.
    pub fn set_max_swap_slippage_bps(env: Env, admin: Address, max_bps: u32) {
        Self::require_not_paused(&env);
        admin.require_auth();
        Self::require_stored_admin(&env, &admin, EscrowErrorExt6::OnlyAdminCanSetSwapRouter);
        if max_bps > 10_000 {
            panic_with_error!(&env, EscrowErrorExt6::SwapSlippageBpsOutOfRange);
        }

        env.storage().instance().set(&DataKey3::MaxSwapSlippageBps, &max_bps);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// #1248: Get the max swap slippage in bps (0 when unset).
    pub fn get_max_swap_slippage_bps(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey3::MaxSwapSlippageBps)
            .unwrap_or(0)
    }

    /// #1248: Seller sets the token their release payout is swapped into.
    /// Passing the escrow's own token clears the preference. Non-default tokens
    /// must pass the whitelist and have their swap pair allowlisted.
    pub fn set_preferred_payout_token(env: Env, seller: Address, escrow_id: u32, token: Address) {
        Self::require_not_paused(&env);
        seller.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");
        if seller != escrow.seller {
            panic_with_error!(&env, EscrowErrorExt6::OnlySellerCanSetPayoutToken);
        }
        if !Self::is_open_escrow_status(escrow.status) {
            panic_with_error!(&env, EscrowError::EscrowIsNotActive);
        }

        let key = DataKey3::PreferredPayoutToken(escrow_id);
        if token == escrow.token {
            env.storage().persistent().remove(&key);
        } else {
            Self::require_token_allowed(&env, &token);
            let swap_pair_allowed = env
                .storage()
                .instance()
                .get::<DataKey, Address>(&DataKey::TokenWhitelistContract)
                .map(|wl| {
                    TokenWhitelistClient::new(&env, &wl)
                        .is_swap_pair_allowed(&escrow.token, &token)
                })
                .unwrap_or(false);
            if !swap_pair_allowed {
                panic_with_error!(&env, EscrowErrorExt6::PayoutTokenSwapPairNotAllowed);
            }

            env.storage().persistent().set(&key, &token);
            env.storage()
                .persistent()
                .extend_ttl(&key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        }

        events::emit_preferred_payout_token_set(&env, escrow_id, seller, token);
    }

    /// #1248: Get the seller's preferred payout token for an escrow, if any.
    pub fn get_preferred_payout_token(env: Env, escrow_id: u32) -> Option<Address> {
        env.storage()
            .persistent()
            .get(&DataKey3::PreferredPayoutToken(escrow_id))
    }

    pub fn pause_contract(env: Env, admin: Address, reason: String) {
        Self::require_or_bootstrap_admin(&env, &admin);

        if Self::is_paused(env.clone()) {
            panic_with_error!(&env, EscrowErrorExt2::ContractAlreadyPaused);
        }

        env.storage().instance().set(&DataKey::Paused, &true);
        env.storage().instance().set(&DataKey::PauseReason, &reason);

        events::emit_contract_paused(&env, admin, reason, env.ledger().timestamp());
    }

    pub fn resume_contract(env: Env, admin: Address) {
        Self::require_admin(&env, &admin);

        if !Self::is_paused(env.clone()) {
            panic_with_error!(&env, EscrowErrorExt2::ContractIsNotPaused);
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

    pub fn get_pause_reason(env: Env) -> String {
        env.storage()
            .instance()
            .get(&DataKey::PauseReason)
            .unwrap_or(String::from_str(&env, ""))
    }

    /// Add a token to the allowlist. Admin only.
    pub fn add_allowed_token(env: Env, admin: Address, token: Address) {
        Self::require_admin(&env, &admin);
        env.storage()
            .instance()
            .set(&DataKey::AllowedToken(token.clone()), &true);
        env.storage()
            .instance()
            .set(&DataKey2::AllowlistActivated, &true);
        events::emit_token_allowlisted(&env, admin, token);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Remove a token from the allowlist. Admin only.
    pub fn remove_allowed_token(env: Env, admin: Address, token: Address) {
        Self::require_admin(&env, &admin);
        env.storage()
            .instance()
            .remove(&DataKey::AllowedToken(token.clone()));
        events::emit_token_removed_from_allowlist(&env, admin, token);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Create a reusable escrow template. Returns the template ID.
    pub fn create_escrow_template(
        env: Env,
        creator: Address,
        config: EscrowTemplateConfig,
    ) -> u32 {
        creator.require_auth();

        let is_allowed = env
            .storage()
            .instance()
            .get(&DataKey::AllowedToken(config.token.clone()))
            .unwrap_or(false);
        if !is_allowed {
            panic_with_error!(&env, EscrowErrorExt2::TokenNotAllowed);
        }
        if config.deadline_duration == 0 {
            panic_with_error!(&env, EscrowErrorExt2::DeadlineDurationMustBePositive);
        }

        let mut counter: u32 = env
            .storage()
            .instance()
            .get(&DataKey::TemplateCounter)
            .unwrap_or(0);
        let template_id = counter;
        counter += 1;
        env.storage()
            .instance()
            .set(&DataKey::TemplateCounter, &counter);

        let template = EscrowTemplate {
            id: template_id,
            creator: creator.clone(),
            config,
            active: true,
        };
        env.storage()
            .persistent()
            .set(&DataKey::Template(template_id), &template);
        env.storage().persistent().extend_ttl(
            &DataKey::Template(template_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_escrow_template_created(&env, template_id, creator);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);

        template_id
    }

    /// Create an escrow from an existing template. Any caller may use any active template.
    pub fn create_escrow_from_template(
        env: Env,
        buyer: Address,
        seller: Address,
        template_id: u32,
        amount: i128,
    ) -> u32 {
        Self::require_not_paused(&env);
        buyer.require_auth();

        let template: EscrowTemplate = env
            .storage()
            .persistent()
            .get(&DataKey::Template(template_id))
            .expect("Template not found");

        if !template.active {
            panic_with_error!(&env, EscrowErrorExt2::TemplateIsDeactivated);
        }
        if amount <= 0 {
            panic_with_error!(&env, EscrowError::EscrowAmountMustBePositive);
        }

        let deadline = env.ledger().timestamp() + template.config.deadline_duration;

        let client = token::Client::new(&env, &template.config.token);
        client.transfer(&buyer, &env.current_contract_address(), &amount);

        let escrow_id = Self::next_escrow_id(&env);
        let mut single_seller = Vec::new(&env);
        single_seller.push_back((seller.clone(), 10_000u32));
        Self::record_status_history(&env, escrow_id, EscrowStatus::Active);
        let escrow = Escrow {
            id: escrow_id,
            buyer: buyer.clone(),
            seller: seller.clone(),
            arbiter: template.config.arbiter.clone(),
            amount,
            original_amount: amount,
            token: template.config.token.clone(),
            status: EscrowStatus::Active,
            created_at: env.ledger().timestamp(),
            deadline,
            metadata_hash: None,
            sellers: single_seller,
            extensions: EscrowExtensions {
                auto_renew: false,
                renewal_count: 0,
                renewals_remaining: 0,
                dispute_timeout_seconds: None,
                buyer_inactivity_secs: 0,
                min_lock_until: None,
                release_base: None,
                release_quote: None,
                release_comparison: None,
                release_threshold_price: None,
                arbiter_fee_bps: None,
                dispute_default_winner: None,
                required_collateral_bps: 0,
                collateral_forfeit_bps: 0,
                collateral_deposit_deadline: 0,
                collateral_amount: 0,
                delivery_proof_hash: None,
                inspector: None,
                auto_renew_max_renewals: None,

                auto_renew_interval_ledgers: None,
                renewals_completed: 0,
            },
            top_up_history: Vec::new(&env),
            top_up_acknowledged: true,
        };

        Self::save_escrow(&env, escrow_id, &escrow);

        events::emit_escrow_created(
            &env,
            escrow_id,
            buyer,
            seller,
            template.config.arbiter,
            amount,
            template.config.token,
            deadline,
        );
        events::emit_escrow_created_from_template(&env, escrow_id, template_id);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);

        escrow_id
    }
    /// Add an arbiter to the pool. Admin only.
    pub fn add_arbiter(env: Env, admin: Address, arbiter: Address) {
        Self::require_admin(&env, &admin);
        let mut pool: Vec<Address> = env
            .storage()
            .instance()
            .get(&DataKey::ArbiterPool)
            .unwrap_or(Vec::new(&env));
        for i in 0..pool.len() {
            if pool.get(i).unwrap() == arbiter {
                panic_with_error!(&env, EscrowErrorExt2::ArbiterAlreadyPool);
            }
        }
        pool.push_back(arbiter.clone());
        env.storage()
            .instance()
            .set(&DataKey::ArbiterPool, &pool);
        events::emit_arbiter_pool_updated(&env, arbiter, true);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Remove an arbiter from the pool. Admin only.
    /// Active escrows with this arbiter are flagged via ArbiterNeedsReplacement.
    pub fn remove_arbiter(env: Env, admin: Address, arbiter: Address, escrow_ids: Vec<u32>) {
        Self::require_admin(&env, &admin);
        if escrow_ids.len() > 20 {
            panic_with_error!(&env, EscrowErrorExt4::ArbiterIdsBatchTooLarge);
        }
        let pool: Vec<Address> = env
            .storage()
            .instance()
            .get(&DataKey::ArbiterPool)
            .expect("Arbiter pool is empty");
        let mut found = false;
        let mut new_pool: Vec<Address> = Vec::new(&env);
        for i in 0..pool.len() {
            let a = pool.get(i).unwrap();
            if a == arbiter {
                found = true;
            } else {
                new_pool.push_back(a);
            }
        }
        if !found {
            panic_with_error!(&env, EscrowErrorExt2::ArbiterNotPool);
        }
        // Reset index if it would go out of bounds
        let next_idx: u32 = env
            .storage()
            .instance()
            .get(&DataKey::NextArbiterIndex)
            .unwrap_or(0);
        if new_pool.is_empty() || next_idx >= new_pool.len() {
            env.storage()
                .instance()
                .set(&DataKey::NextArbiterIndex, &0u32);
        }
        env.storage()
            .instance()
            .set(&DataKey::ArbiterPool, &new_pool);
        // Flag active escrows that used this arbiter
        for i in 0..escrow_ids.len() {
            let eid = escrow_ids.get(i).unwrap();
            if let Some(escrow) = env
                .storage()
                .persistent()
                .get::<DataKey, Escrow>(&DataKey::Escrow(eid))
            {
                if escrow.arbiter == arbiter && Self::is_open_escrow_status(escrow.status) {
                    env.storage()
                        .persistent()
                        .set(&DataKey::ArbiterNeedsReplacement(eid), &true);
                }
            }
        }
        events::emit_arbiter_pool_updated(&env, arbiter, false);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Create an escrow with the next arbiter from the pool (round-robin).
    pub fn create_escrow_with_pool_arbiter(
        env: Env,
        buyer: Address,
        seller: Address,
        amount: i128,
        token: Address,
        deadline: u64,
    ) -> u32 {
        Self::require_not_paused(&env);
        buyer.require_auth();

        if amount <= 0 {
            panic_with_error!(&env, EscrowError::EscrowAmountMustBePositive);
        }
        if deadline <= env.ledger().timestamp() {
            panic_with_error!(&env, EscrowError::DeadlineMustBeFuture);
        }
        let is_allowed = env
            .storage()
            .instance()
            .get(&DataKey::AllowedToken(token.clone()))
            .unwrap_or(false);
        if !is_allowed {
            panic_with_error!(&env, EscrowErrorExt2::TokenNotAllowed);
        }

        let pool: Vec<Address> = env
            .storage()
            .instance()
            .get(&DataKey::ArbiterPool)
            .unwrap_or(Vec::new(&env));
        if pool.is_empty() {
            panic_with_error!(&env, EscrowErrorExt2::ArbiterPoolIsEmpty);
        }

        let idx: u32 = env
            .storage()
            .instance()
            .get(&DataKey::NextArbiterIndex)
            .unwrap_or(0);
        let arbiter = pool.get(idx % pool.len()).unwrap();
        let next_idx = (idx + 1) % pool.len();
        env.storage()
            .instance()
            .set(&DataKey::NextArbiterIndex, &next_idx);

        let client = token::Client::new(&env, &token);
        client.transfer(&buyer, &env.current_contract_address(), &amount);

        let escrow_id = Self::next_escrow_id(&env);
        let mut single_seller = Vec::new(&env);
        single_seller.push_back((seller.clone(), 10_000u32));
        Self::record_status_history(&env, escrow_id, EscrowStatus::Active);
        let escrow = Escrow {
            id: escrow_id,
            buyer: buyer.clone(),
            seller: seller.clone(),
            arbiter: arbiter.clone(),
            amount,
            original_amount: amount,
            token: token.clone(),
            status: EscrowStatus::Active,
            created_at: env.ledger().timestamp(),
            deadline,
            metadata_hash: None,
            sellers: single_seller,
            extensions: EscrowExtensions {
                auto_renew: false,
                renewal_count: 0,
                renewals_remaining: 0,
                dispute_timeout_seconds: None,
                buyer_inactivity_secs: 0,
                min_lock_until: None,
                release_base: None,
                release_quote: None,
                release_comparison: None,
                release_threshold_price: None,
                arbiter_fee_bps: None,
                dispute_default_winner: None,
                required_collateral_bps: 0,
                collateral_forfeit_bps: 0,
                collateral_deposit_deadline: 0,
                collateral_amount: 0,
                delivery_proof_hash: None,
                inspector: None,
                auto_renew_max_renewals: None,

                auto_renew_interval_ledgers: None,
                renewals_completed: 0,
            },
            top_up_history: Vec::new(&env),
            top_up_acknowledged: true,
        };

        Self::save_escrow(&env, escrow_id, &escrow);

        events::emit_escrow_created(
            &env, escrow_id, buyer, seller, arbiter.clone(), amount, token, deadline,
        );
        events::emit_arbiter_assigned(&env, escrow_id, arbiter);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);

        escrow_id
    }

    /// Update a template's config. Only the template creator can call this.
    pub fn update_escrow_template(
        env: Env,
        creator: Address,
        template_id: u32,
        new_config: EscrowTemplateConfig,
    ) {
        creator.require_auth();

        let mut template: EscrowTemplate = env
            .storage()
            .persistent()
            .get(&DataKey::Template(template_id))
            .expect("Template not found");

        if template.creator != creator {
            panic_with_error!(&env, EscrowErrorExt2::OnlyTemplateCreatorCanUpdate);
        }
        if !template.active {
            panic_with_error!(&env, EscrowErrorExt2::TemplateIsDeactivated);
        }

        let is_allowed = env
            .storage()
            .instance()
            .get(&DataKey::AllowedToken(new_config.token.clone()))
            .unwrap_or(false);
        if !is_allowed {
            panic_with_error!(&env, EscrowErrorExt2::TokenNotAllowed);
        }
        if new_config.deadline_duration == 0 {
            panic_with_error!(&env, EscrowErrorExt2::DeadlineDurationMustBePositive);
        }

        template.config = new_config;
        env.storage()
            .persistent()
            .set(&DataKey::Template(template_id), &template);
        env.storage().persistent().extend_ttl(
            &DataKey::Template(template_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_escrow_template_updated(&env, template_id, creator);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Deactivate a template. Only the template creator can call this.
    pub fn deactivate_escrow_template(env: Env, creator: Address, template_id: u32) {
        creator.require_auth();

        let mut template: EscrowTemplate = env
            .storage()
            .persistent()
            .get(&DataKey::Template(template_id))
            .expect("Template not found");

        if template.creator != creator {
            panic_with_error!(&env, EscrowErrorExt2::OnlyTemplateCreatorCanDeactivate);
        }
        if !template.active {
            panic_with_error!(&env, EscrowErrorExt3::TemplateAlreadyDeactivated);
        }

        template.active = false;
        env.storage()
            .persistent()
            .set(&DataKey::Template(template_id), &template);

        events::emit_escrow_template_deactivated(&env, template_id, creator);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Get template details.
    pub fn get_escrow_template(env: Env, template_id: u32) -> EscrowTemplate {
        env.storage()
            .persistent()
            .get(&DataKey::Template(template_id))
            .expect("Template not found")
    }

    // -------------------------------------------------------------------------
    // #150: Seller-Favored Auto-Release on Prolonged Buyer Inactivity
    // -------------------------------------------------------------------------

    /// Claim an inactivity-based release to seller.
    /// Callable only by the escrow's seller after `buyer_inactivity_secs`
    /// have elapsed without any buyer action. Disabled when the field is 0.
    pub fn claim_inactivity_release(env: Env, seller: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        seller.require_auth();

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if escrow.extensions.buyer_inactivity_secs == 0 {
            panic_with_error!(&env, EscrowErrorExt3::InactivityReleaseIsNotEnabledEscrow);
        }

        if !Self::is_open_escrow_status(escrow.status) {
            panic_with_error!(&env, EscrowError::EscrowIsNotActive);
        }

        if seller != escrow.seller {
            panic_with_error!(&env, EscrowErrorExt3::OnlyEscrowSellerCanClaimInactivityRelease);
        }

        let last_action: u64 = env
            .storage()
            .persistent()
            .get(&DataKey::LastBuyerAction(escrow_id))
            .unwrap_or(escrow.created_at);

        let now = Self::escrow_clock(&env, escrow_id);
        let inactivity_seconds = now.saturating_sub(last_action);

        if inactivity_seconds < escrow.extensions.buyer_inactivity_secs {
            panic_with_error!(&env, EscrowErrorExt3::BuyerInactivityWindowHasNotElapsed);
        }

        let client = token::Client::new(&env, &escrow.token);
        client.transfer(
            &env.current_contract_address(),
            &escrow.seller,
            &escrow.amount,
        );

        escrow.status = EscrowStatus::Released;
        Self::record_status_history(&env, escrow_id, EscrowStatus::Released);

        Self::save_escrow(&env, escrow_id, &escrow);

        events::emit_inactivity_release_triggered(&env, escrow_id, seller, inactivity_seconds);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    // -------------------------------------------------------------------------
    // #229: Escrow Mutual Cancellation with Configurable Penalty
    // -------------------------------------------------------------------------

    /// Admin sets the cancellation penalty in basis points (applied to initiator's share).
    pub fn set_cancellation_penalty_bps(env: Env, admin: Address, penalty_bps: u32) {
        Self::require_not_paused(&env);
        Self::require_or_bootstrap_admin(&env, &admin);
        if penalty_bps > 10_000 {
            panic_with_error!(&env, EscrowErrorExt3::PenaltyCannotExceed10000Bps);
        }
        env.storage()
            .instance()
            .set(&DataKey::CancellationPenaltyBps, &penalty_bps);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Admin sets the response window in seconds for cancellation requests.
    pub fn set_cancellation_response_window(env: Env, admin: Address, window_seconds: u64) {
        Self::require_not_paused(&env);
        Self::require_or_bootstrap_admin(&env, &admin);
        if window_seconds == 0 {
            panic_with_error!(&env, EscrowErrorExt3::ResponseWindowMustBePositive);
        }
        env.storage()
            .instance()
            .set(&DataKey::CancellationResponseWindow, &window_seconds);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Either party (buyer or seller) requests mutual cancellation of an active escrow.
    pub fn request_cancellation(env: Env, caller: Address, escrow_id: u32, reason_hash: BytesN<32>) {
        Self::require_not_paused(&env);
        caller.require_auth();

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if !Self::is_open_escrow_status(escrow.status) {
            panic_with_error!(&env, EscrowError::EscrowIsNotActive);
        }

        if caller != escrow.buyer && caller != escrow.seller {
            panic_with_error!(&env, EscrowErrorExt3::OnlyBuyerOrSellerCanRequestCancellation);
        }

        let window: u64 = env
            .storage()
            .instance()
            .get(&DataKey::CancellationResponseWindow)
            .unwrap_or(7 * 24 * 60 * 60); // default 7 days

        let now = env.ledger().timestamp();
        let expires_at = now + window;

        let request = CancellationRequest {
            initiator: caller.clone(),
            reason_hash,
            requested_at: now,
            expires_at,
        };

        env.storage()
            .persistent()
            .set(&DataKey::CancellationRequest(escrow_id), &request);
        env.storage().persistent().extend_ttl(
            &DataKey::CancellationRequest(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        escrow.status = EscrowStatus::CancellationPending;
        Self::record_status_history(&env, escrow_id, EscrowStatus::CancellationPending);
        Self::save_escrow(&env, escrow_id, &escrow);

        events::emit_cancellation_requested(&env, escrow_id, caller, expires_at);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// The counterparty accepts the cancellation request.
    /// Full escrow amount minus penalty (applied to initiator) is returned to buyer.
    /// Penalty goes to fee collector.
    pub fn accept_cancellation(env: Env, caller: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        caller.require_auth();

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if escrow.status != EscrowStatus::CancellationPending {
            panic_with_error!(&env, EscrowErrorExt3::NoPendingCancellationEscrow);
        }

        let request: CancellationRequest = env
            .storage()
            .persistent()
            .get(&DataKey::CancellationRequest(escrow_id))
            .expect("Cancellation request not found");

        let now = env.ledger().timestamp();

        // Check if request has expired — auto-restore Active
        if now > request.expires_at {
            escrow.status = EscrowStatus::Active;
            Self::record_status_history(&env, escrow_id, EscrowStatus::Active);
            Self::save_escrow(&env, escrow_id, &escrow);
            env.storage()
                .persistent()
                .remove(&DataKey::CancellationRequest(escrow_id));
            events::emit_cancellation_expired(&env, escrow_id);
            return;
        }

        // Caller must be the counterparty (not the initiator)
        if caller == request.initiator {
            panic_with_error!(&env, EscrowErrorExt3::InitiatorCannotAcceptTheirOwnCancellationRequest);
        }
        if caller != escrow.buyer && caller != escrow.seller {
            panic_with_error!(&env, EscrowErrorExt3::OnlyBuyerOrSellerCanAcceptCancellation);
        }

        let penalty_bps: u32 = env
            .storage()
            .instance()
            .get(&DataKey::CancellationPenaltyBps)
            .unwrap_or(0);

        let penalty_amount = if penalty_bps > 0 {
            (escrow.amount as u128 * penalty_bps as u128 / 10_000) as i128
        } else {
            0
        };

        let return_amount = escrow.amount - penalty_amount;

        let token_client = token::Client::new(&env, &escrow.token);

        // Return funds to buyer
        if return_amount > 0 {
            Self::transfer_to_buyers(&env, &escrow, return_amount, escrow_id);
        }

        // Send penalty to fee collector if configured
        if penalty_amount > 0 {
            if let Some(fee_recipient) = env
                .storage()
                .instance()
                .get::<DataKey, Address>(&DataKey::FeeRecipient)
            {
                token_client.transfer(
                    &env.current_contract_address(),
                    &fee_recipient,
                    &penalty_amount,
                );
            } else {
                // No fee recipient — return penalty to buyer too
                Self::transfer_to_buyers(&env, &escrow, penalty_amount, escrow_id);
            }
        }

        // #797: Refund creation bond to buyer on mutual cancellation.
        Self::refund_creation_bond_to_buyer(&env, escrow_id, &escrow);
        Self::refund_fee_sponsorship(&env, escrow_id, &escrow.token);

        escrow.status = EscrowStatus::Refunded;
        Self::record_status_history(&env, escrow_id, EscrowStatus::Refunded);
        // Burn any associated receipt on cancellation accepted
        Self::burn_receipt_if_exists(&env, escrow_id);
        Self::save_escrow(&env, escrow_id, &escrow);
        env.storage()
            .persistent()
            .remove(&DataKey::CancellationRequest(escrow_id));

        events::emit_cancellation_accepted(&env, escrow_id, escrow.buyer, return_amount, penalty_amount);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// The counterparty rejects the cancellation request; escrow resumes Active state.
    pub fn reject_cancellation(env: Env, caller: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        caller.require_auth();

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if escrow.status != EscrowStatus::CancellationPending {
            panic_with_error!(&env, EscrowErrorExt3::NoPendingCancellationEscrow);
        }

        let request: CancellationRequest = env
            .storage()
            .persistent()
            .get(&DataKey::CancellationRequest(escrow_id))
            .expect("Cancellation request not found");

        if caller == request.initiator {
            panic_with_error!(&env, EscrowErrorExt3::InitiatorCannotRejectTheirOwnCancellationRequest);
        }
        if caller != escrow.buyer && caller != escrow.seller {
            panic_with_error!(&env, EscrowErrorExt3::OnlyBuyerOrSellerCanRejectCancellation);
        }

        escrow.status = EscrowStatus::Active;
        Self::record_status_history(&env, escrow_id, EscrowStatus::Active);
        Self::save_escrow(&env, escrow_id, &escrow);
        env.storage()
            .persistent()
            .remove(&DataKey::CancellationRequest(escrow_id));

        events::emit_cancellation_rejected(&env, escrow_id, caller);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Expire a stale cancellation request and restore Active state.
    /// Callable by anyone after the response window has elapsed.
    pub fn expire_cancellation(env: Env, escrow_id: u32) {
        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if escrow.status != EscrowStatus::CancellationPending {
            panic_with_error!(&env, EscrowErrorExt3::NoPendingCancellationEscrow);
        }

        let request: CancellationRequest = env
            .storage()
            .persistent()
            .get(&DataKey::CancellationRequest(escrow_id))
            .expect("Cancellation request not found");

        if env.ledger().timestamp() <= request.expires_at {
            panic_with_error!(&env, EscrowErrorExt3::ResponseWindowHasNotElapsed);
        }

        escrow.status = EscrowStatus::Active;
        Self::record_status_history(&env, escrow_id, EscrowStatus::Active);
        Self::save_escrow(&env, escrow_id, &escrow);
        env.storage()
            .persistent()
            .remove(&DataKey::CancellationRequest(escrow_id));

        events::emit_cancellation_expired(&env, escrow_id);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    // ── #319: Bounty Board for Open Competitive Work Assignment ──────────────

    /// Create a bounty escrow with no pre-assigned seller.
    /// Any whitelisted solver can claim it first-come-first-served.
    pub fn create_bounty(
        env: Env,
        buyer: Address,
        token: Address,
        amount: i128,
        description_hash: BytesN<32>,
        claim_deadline_ledger: u64,
        submission_deadline_ledger: u64,
    ) -> u32 {
        Self::require_not_paused(&env);
        buyer.require_auth();

        if amount <= 0 {
            panic_with_error!(&env, EscrowErrorExt3::BountyAmountMustBePositive);
        }

        let current_time = env.ledger().timestamp();
        if claim_deadline_ledger <= current_time {
            panic_with_error!(&env, EscrowErrorExt3::ClaimDeadlineMustBeFuture);
        }
        if submission_deadline_ledger <= claim_deadline_ledger {
            panic_with_error!(&env, EscrowErrorExt3::SubmissionDeadlineMustBeAfterClaimDeadline);
        }

        // Check token whitelist if configured
        if let Some(whitelist_addr) = env
            .storage()
            .instance()
            .get::<DataKey, Address>(&DataKey::TokenWhitelistContract)
        {
            let whitelist_client = TokenWhitelistClient::new(&env, &whitelist_addr);
            if !whitelist_client.is_whitelisted(&token) {
                panic_with_error!(&env, EscrowErrorExt3::TokenNotWhitelisted);
            }
        }

        // Transfer funds from buyer to contract
        let token_client = token::Client::new(&env, &token);
        token_client.transfer(&buyer, &env.current_contract_address(), &amount);

        // Create escrow with BountyUnclaimed status
        let escrow_id = env
            .storage()
            .instance()
            .get(&DataKey::EscrowCounter)
            .unwrap_or(0u32)
            + 1;
        env.storage()
            .instance()
            .set(&DataKey::EscrowCounter, &escrow_id);

        Self::record_status_history(&env, escrow_id, EscrowStatus::BountyUnclaimed);
        let escrow = Escrow {
            id: escrow_id,
            buyer: buyer.clone(),
            seller: env.current_contract_address(), // Placeholder until claimed
            arbiter: env.current_contract_address(), // No arbiter for bounties
            amount,
            original_amount: amount,
            token: token.clone(),
            status: EscrowStatus::BountyUnclaimed,
            created_at: current_time,
            deadline: submission_deadline_ledger,
            metadata_hash: Some(description_hash.clone()),
            sellers: Vec::new(&env),
            extensions: EscrowExtensions {
                auto_renew: false,
                renewal_count: 0,
                renewals_remaining: 0,
                dispute_timeout_seconds: None,
                buyer_inactivity_secs: 0,
                min_lock_until: None,
                release_base: None,
                release_quote: None,
                release_comparison: None,
                release_threshold_price: None,
                arbiter_fee_bps: None,
                dispute_default_winner: None,
                required_collateral_bps: 0,
                collateral_forfeit_bps: 0,
                collateral_deposit_deadline: 0,
                collateral_amount: 0,
                delivery_proof_hash: None,
                inspector: None,
                auto_renew_max_renewals: None,

                auto_renew_interval_ledgers: None,
                renewals_completed: 0,
            },
            top_up_history: Vec::new(&env),
            top_up_acknowledged: false,
        };

        Self::save_escrow(&env, escrow_id, &escrow);

        let submissions_key = DataKey2::BountySubmissions(escrow_id);
        env.storage().persistent().set(&submissions_key, &Vec::<BountySubmission>::new(&env));
        env.storage().persistent().extend_ttl(&submissions_key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);

        // Store bounty metadata
        let bounty_data = BountyData {
            description_hash: description_hash.clone(),
            claim_deadline_ledger,
            submission_deadline_ledger,
            solver: None,
            submission_hash: None,
            rejection_count: 0,
            fees_disbursed: 0,
        };
        env.storage()
            .persistent()
            .set(&DataKey2::BountyData(escrow_id), &bounty_data);
        env.storage().persistent().extend_ttl(
            &DataKey2::BountyData(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_bounty_created(
            &env,
            escrow_id,
            buyer,
            amount,
            token,
            description_hash,
            claim_deadline_ledger,
            submission_deadline_ledger,
        );

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);

        escrow_id
    }

    /// Claim an unclaimed bounty. First-come-first-served.
    pub fn claim_bounty(env: Env, solver: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        solver.require_auth();

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if escrow.status != EscrowStatus::BountyUnclaimed {
            panic_with_error!(&env, EscrowErrorExt3::BountyIsNotAvailableClaiming);
        }

        let mut bounty_data: BountyData = env
            .storage()
            .persistent()
            .get(&DataKey2::BountyData(escrow_id))
            .expect("Bounty data not found");

        let current_time = env.ledger().timestamp();
        if current_time > bounty_data.claim_deadline_ledger {
            panic_with_error!(&env, EscrowErrorExt3::ClaimDeadlineHasPassed);
        }

        // Update escrow with solver as seller
        escrow.seller = solver.clone();
        escrow.status = EscrowStatus::BountyClaimed;
        Self::record_status_history(&env, escrow_id, EscrowStatus::BountyClaimed);
        Self::save_escrow(&env, escrow_id, &escrow);

        // Update bounty data
        bounty_data.solver = Some(solver.clone());
        env.storage()
            .persistent()
            .set(&DataKey2::BountyData(escrow_id), &bounty_data);
        env.storage().persistent().extend_ttl(
            &DataKey2::BountyData(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_bounty_claimed(&env, escrow_id, solver);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Submit bounty work by the solver.
    pub fn submit_bounty_work(
        env: Env,
        solver: Address,
        escrow_id: u32,
        submission_hash: BytesN<32>,
    ) {
        Self::require_not_paused(&env);
        solver.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if escrow.status != EscrowStatus::BountyClaimed {
            panic_with_error!(&env, EscrowErrorExt3::BountyIsNotClaimedStatus);
        }

        if escrow.seller != solver {
            panic_with_error!(&env, EscrowErrorExt3::OnlyAssignedSolverCanSubmitWork);
        }

        let mut bounty_data: BountyData = env
            .storage()
            .persistent()
            .get(&DataKey2::BountyData(escrow_id))
            .expect("Bounty data not found");

        let current_time = env.ledger().timestamp();
        if current_time > bounty_data.submission_deadline_ledger {
            panic_with_error!(&env, EscrowErrorExt3::SubmissionDeadlineHasPassed);
        }

        // Store submission hash
        bounty_data.submission_hash = Some(submission_hash.clone());
        env.storage().persistent().set(&DataKey2::BountyData(escrow_id), &bounty_data);

        let submissions_key = DataKey2::BountySubmissions(escrow_id);
        let mut submissions: Vec<BountySubmission> = env
            .storage()
            .persistent()
            .get(&submissions_key)
            .unwrap_or(Vec::new(&env));
        submissions.push_back(BountySubmission {
            solver: solver.clone(),
            submission_hash: submission_hash.clone(),
            submitted_at: env.ledger().timestamp(),
        });
        env.storage().persistent().set(&submissions_key, &submissions);
        env.storage().persistent().extend_ttl(&submissions_key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        env.storage().persistent().extend_ttl(
            &DataKey2::BountyData(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_bounty_work_submitted(&env, escrow_id, solver, submission_hash);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Approve bounty submission and release funds to solver.
    pub fn approve_bounty_submission(env: Env, buyer: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        buyer.require_auth();

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if escrow.buyer != buyer {
            panic_with_error!(&env, EscrowErrorExt3::OnlyBuyerCanApproveSubmission);
        }

        if escrow.status != EscrowStatus::BountyClaimed {
            panic_with_error!(&env, EscrowErrorExt3::BountyIsNotClaimedStatus);
        }

        let bounty_data: BountyData = env
            .storage()
            .persistent()
            .get(&DataKey2::BountyData(escrow_id))
            .expect("Bounty data not found");

        if bounty_data.submission_hash.is_none() {
            panic_with_error!(&env, EscrowErrorExt3::NoSubmissionHasBeenMade);
        }

        let solver = escrow.seller.clone();
        let amount = escrow.amount;
        let token_client = token::Client::new(&env, &escrow.token);

        // Release funds to solver
        token_client.transfer(&env.current_contract_address(), &solver, &amount);

        // Update escrow status
        escrow.status = EscrowStatus::Released;
        Self::record_status_history(&env, escrow_id, EscrowStatus::Released);
        Self::save_escrow(&env, escrow_id, &escrow);

        events::emit_bounty_awarded(&env, escrow_id, solver, amount);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Reject bounty submission and re-open for new claims (up to MAX_REJECTION_ROUNDS).
    pub fn reject_bounty_submission(env: Env, buyer: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        buyer.require_auth();

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if escrow.buyer != buyer {
            panic_with_error!(&env, EscrowErrorExt3::OnlyBuyerCanRejectSubmission);
        }

        if escrow.status != EscrowStatus::BountyClaimed {
            panic_with_error!(&env, EscrowErrorExt3::BountyIsNotClaimedStatus);
        }

        let mut bounty_data: BountyData = env
            .storage()
            .persistent()
            .get(&DataKey2::BountyData(escrow_id))
            .expect("Bounty data not found");

        let max_rejections: u32 = env
            .storage()
            .instance()
            .get(&DataKey2::MaxBountyRejectionRounds)
            .unwrap_or(DEFAULT_MAX_BOUNTY_REJECTION_ROUNDS);

        if bounty_data.rejection_count >= max_rejections {
            panic_with_error!(&env, EscrowErrorExt3::MaximumRejectionRoundsReached);
        }

        let rejected_solver = escrow.seller.clone();

        // Reset bounty to unclaimed state
        escrow.seller = env.current_contract_address();
        escrow.status = EscrowStatus::BountyUnclaimed;
        Self::record_status_history(&env, escrow_id, EscrowStatus::BountyUnclaimed);
        Self::save_escrow(&env, escrow_id, &escrow);

        // Update bounty data
        bounty_data.solver = None;
        bounty_data.submission_hash = None;
        bounty_data.rejection_count += 1;
        env.storage()
            .persistent()
            .set(&DataKey2::BountyData(escrow_id), &bounty_data);
        env.storage().persistent().extend_ttl(
            &DataKey2::BountyData(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_bounty_rejected(&env, escrow_id, rejected_solver, bounty_data.rejection_count);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Cancel bounty and refund buyer (only if unclaimed or after claim deadline).
    pub fn cancel_bounty(env: Env, buyer: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        buyer.require_auth();

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if escrow.buyer != buyer {
            panic_with_error!(&env, EscrowErrorExt3::OnlyBuyerCanCancelBounty);
        }

        let bounty_data: BountyData = env
            .storage()
            .persistent()
            .get(&DataKey2::BountyData(escrow_id))
            .expect("Bounty data not found");

        let current_time = env.ledger().timestamp();

        // Can cancel if unclaimed, or if claim deadline passed and still unclaimed
        if escrow.status == EscrowStatus::BountyUnclaimed {
            // Allow cancellation anytime if unclaimed
        } else if escrow.status == EscrowStatus::BountyClaimed
            && current_time > bounty_data.claim_deadline_ledger
        {
            // Allow cancellation if claim deadline passed (edge case)
        } else {
            panic_with_error!(&env, EscrowErrorExt3::CannotCancelBountyCurrentState);
        }

        let refund_amount = escrow
            .amount
            .checked_sub(bounty_data.fees_disbursed)
            .expect("Disbursed fees exceed bounty amount");
        // Refund buyer
        if refund_amount > 0 {
            Self::transfer_to_buyers(&env, &escrow, refund_amount, escrow_id);
        }

        // Update escrow status
        escrow.status = EscrowStatus::Refunded;
        Self::record_status_history(&env, escrow_id, EscrowStatus::Refunded);
        Self::save_escrow(&env, escrow_id, &escrow);

        events::emit_bounty_cancelled(&env, escrow_id, buyer, refund_amount);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Admin function to set max batch size for batch escrow creation.
    pub fn set_max_batch_size(env: Env, admin: Address, max_batch_size: u32) {
        Self::require_not_paused(&env);
        admin.require_auth();

        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Not initialized");
        if admin != stored_admin {
            panic_with_error!(&env, EscrowErrorExt3::OnlyAdminCanSetMaxBountyRejectionRounds);
        }
        if max_batch_size == 0 {
            panic_with_error!(&env, EscrowError::BatchMustContainAtLeastOneEscrowConfig);
        }

        env.storage().instance().set(&DataKey2::MaxEscrowBatchSize, &max_batch_size);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Admin function to set max bounty rejection rounds.
    pub fn set_max_bounty_rejection_rounds(env: Env, admin: Address, max_rounds: u32) {
        Self::require_not_paused(&env);
        admin.require_auth();

        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Not initialized");
        if admin != stored_admin {
            panic_with_error!(&env, EscrowErrorExt3::OnlyAdminCanSetMaxBountyRejectionRounds);
        }

        env.storage()
            .instance()
            .set(&DataKey2::MaxBountyRejectionRounds, &max_rounds);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Get bounty data for an escrow.
    pub fn get_bounty_data(env: Env, escrow_id: u32) -> Option<BountyData> {
        env.storage()
            .persistent()
            .get(&DataKey2::BountyData(escrow_id))
    }

    /// List bounty submissions in a paginated manner for a given bounty.
    pub fn list_bounty_submissions(env: Env, escrow_id: u32, offset: u32, limit: u32) -> Vec<BountySubmission> {
        let submissions: Vec<BountySubmission> = env
            .storage()
            .persistent()
            .get(&DataKey2::BountySubmissions(escrow_id))
            .unwrap_or(Vec::new(&env));
        let mut result = Vec::new(&env);
        let end = if limit == 0 { submissions.len() } else { offset.saturating_add(limit).min(submissions.len()) };
        for i in offset..end {
            let submission = submissions.get(i).unwrap();
            result.push_back(submission);
        }
        result
    }

    // ── #376: Bounty Board Milestone Gating with Verifier Sign-Off Chain ──────

    /// #376: Create a milestone-gated bounty. The buyer funds the full sum of
    /// all milestone amounts up front. Each milestone is released to the solver
    /// only after its designated verifier signs off, and milestones must be
    /// completed strictly in order (milestone N+1 cannot be submitted until
    /// milestone N has been verified and paid). Any whitelisted solver may
    /// claim it via the standard `claim_bounty` flow.
    pub fn create_milestone_bounty(
        env: Env,
        buyer: Address,
        token: Address,
        milestones: Vec<BountyMilestoneInput>,
        claim_deadline_ledger: u64,
        submission_deadline_ledger: u64,
    ) -> u32 {
        Self::require_not_paused(&env);
        buyer.require_auth();

        if milestones.is_empty() {
            panic_with_error!(&env, EscrowErrorExt3::BountyMustHaveAtLeastOneMilestone);
        }

        let current_time = env.ledger().timestamp();
        if claim_deadline_ledger <= current_time {
            panic_with_error!(&env, EscrowErrorExt3::ClaimDeadlineMustBeFuture);
        }
        if submission_deadline_ledger <= claim_deadline_ledger {
            panic_with_error!(&env, EscrowErrorExt3::SubmissionDeadlineMustBeAfterClaimDeadline);
        }

        // Validate milestone amounts and compute the total escrow amount.
        let mut total_amount: i128 = 0;
        for m in milestones.iter() {
            if m.amount <= 0 {
                panic_with_error!(&env, EscrowErrorExt::MilestoneAmountMustBePositive);
            }
            total_amount += m.amount;
        }

        // Check token whitelist if configured.
        if let Some(whitelist_addr) = env
            .storage()
            .instance()
            .get::<DataKey, Address>(&DataKey::TokenWhitelistContract)
        {
            let whitelist_client = TokenWhitelistClient::new(&env, &whitelist_addr);
            if !whitelist_client.is_whitelisted(&token) {
                panic_with_error!(&env, EscrowErrorExt3::TokenNotWhitelisted);
            }
        }

        // Transfer the full bounty amount from buyer to contract.
        let token_client = token::Client::new(&env, &token);
        token_client.transfer(&buyer, &env.current_contract_address(), &total_amount);

        // Allocate escrow id.
        let escrow_id = env
            .storage()
            .instance()
            .get(&DataKey::EscrowCounter)
            .unwrap_or(0u32)
            + 1;
        env.storage()
            .instance()
            .set(&DataKey::EscrowCounter, &escrow_id);

        let first_hash = milestones.get(0).unwrap().description_hash.clone();

        Self::record_status_history(&env, escrow_id, EscrowStatus::BountyUnclaimed);
        let escrow = Escrow {
            id: escrow_id,
            buyer: buyer.clone(),
            seller: env.current_contract_address(), // Placeholder until claimed
            arbiter: env.current_contract_address(), // No arbiter for bounties
            amount: total_amount,
            original_amount: total_amount,
            token: token.clone(),
            status: EscrowStatus::BountyUnclaimed,
            created_at: current_time,
            deadline: submission_deadline_ledger,
            metadata_hash: Some(first_hash),
            sellers: Vec::new(&env),
            extensions: EscrowExtensions {
                auto_renew: false,
                renewal_count: 0,
                renewals_remaining: 0,
                dispute_timeout_seconds: None,
                buyer_inactivity_secs: 0,
                min_lock_until: None,
                release_base: None,
                release_quote: None,
                release_comparison: None,
                release_threshold_price: None,
                arbiter_fee_bps: None,
                dispute_default_winner: None,
                required_collateral_bps: 0,
                collateral_forfeit_bps: 0,
                collateral_deposit_deadline: 0,
                collateral_amount: 0,
                delivery_proof_hash: None,
                inspector: None,
                auto_renew_max_renewals: None,

                auto_renew_interval_ledgers: None,
                renewals_completed: 0,
            },
            top_up_history: Vec::new(&env),
            top_up_acknowledged: false,
        };

        Self::save_escrow(&env, escrow_id, &escrow);

        // Store bounty metadata so the standard claim flow (claim_bounty) applies.
        let bounty_data = BountyData {
            description_hash: milestones.get(0).unwrap().description_hash.clone(),
            claim_deadline_ledger,
            submission_deadline_ledger,
            solver: None,
            submission_hash: None,
            rejection_count: 0,
            fees_disbursed: 0,
        };
        env.storage()
            .persistent()
            .set(&DataKey2::BountyData(escrow_id), &bounty_data);
        env.storage().persistent().extend_ttl(
            &DataKey2::BountyData(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        // Build and store the ordered milestone schedule, all Pending.
        let mut states: Vec<BountyMilestone> = Vec::new(&env);
        for m in milestones.iter() {
            states.push_back(BountyMilestone {
                description_hash: m.description_hash.clone(),
                verifier: m.verifier.clone(),
                amount: m.amount,
                status: BountyMilestoneStatus::Pending,
                deliverable_hash: None,
            });
        }
        let milestone_count = states.len();
        env.storage()
            .persistent()
            .set(&DataKey2::BountyMilestones(escrow_id), &states);
        env.storage().persistent().extend_ttl(
            &DataKey2::BountyMilestones(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_bounty_milestone_created(&env, escrow_id, buyer, milestone_count, total_amount);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);

        escrow_id
    }

    /// #376: Submit a deliverable for a specific milestone. Callable only by the
    /// solver who claimed the bounty. Milestones must be submitted in order:
    /// milestone `index` cannot be submitted until every earlier milestone has
    /// been verified and paid.
    pub fn submit_bounty_milestone(
        env: Env,
        solver: Address,
        escrow_id: u32,
        index: u32,
        deliverable_hash: BytesN<32>,
    ) {
        Self::require_not_paused(&env);
        solver.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if escrow.status != EscrowStatus::BountyClaimed {
            panic_with_error!(&env, EscrowErrorExt3::BountyMustBeClaimedBeforeSubmittingMilestones);
        }
        if escrow.seller != solver {
            panic_with_error!(&env, EscrowErrorExt3::OnlySolverCanSubmitMilestones);
        }

        let current_time = Self::escrow_clock(&env, escrow_id);
        if current_time > escrow.deadline {
            panic_with_error!(&env, EscrowErrorExt3::SubmissionDeadlineHasPassed);
        }

        let mut states: Vec<BountyMilestone> = env
            .storage()
            .persistent()
            .get(&DataKey2::BountyMilestones(escrow_id))
            .expect("No milestones for this bounty");

        if index >= states.len() {
            panic_with_error!(&env, EscrowErrorExt3::MilestoneIndexOutBounds);
        }

        // Enforce strict ordering: all earlier milestones must already be paid.
        let mut i: u32 = 0;
        while i < index {
            if states.get(i).unwrap().status != BountyMilestoneStatus::Paid {
                panic_with_error!(&env, EscrowErrorExt3::PreviousMilestoneNotYetVerified);
            }
            i += 1;
        }

        let mut milestone = states.get(index).unwrap();
        if milestone.status != BountyMilestoneStatus::Pending {
            panic_with_error!(&env, EscrowErrorExt3::MilestoneIsNotAwaitingSubmission);
        }

        milestone.status = BountyMilestoneStatus::Submitted;
        milestone.deliverable_hash = Some(deliverable_hash.clone());
        states.set(index, milestone);

        env.storage()
            .persistent()
            .set(&DataKey2::BountyMilestones(escrow_id), &states);
        env.storage().persistent().extend_ttl(
            &DataKey2::BountyMilestones(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_bounty_milestone_submitted(&env, escrow_id, index, solver, deliverable_hash);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// #376: Verify (sign off) a submitted milestone. Callable only by the
    /// milestone's designated verifier. On success the milestone's tranche is
    /// transferred to the solver and the milestone is marked Paid; once every
    /// milestone is paid the escrow is marked Released.
    pub fn verify_bounty_milestone(env: Env, escrow_id: u32, index: u32) {
        Self::require_not_paused(&env);

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if escrow.status != EscrowStatus::BountyClaimed {
            panic_with_error!(&env, EscrowErrorExt3::BountyIsNotClaimedStatus);
        }

        let mut states: Vec<BountyMilestone> = env
            .storage()
            .persistent()
            .get(&DataKey2::BountyMilestones(escrow_id))
            .expect("No milestones for this bounty");

        if index >= states.len() {
            panic_with_error!(&env, EscrowErrorExt::MilestoneIndexOutRange);
        }

        let mut milestone = states.get(index).unwrap();

        // Only the designated verifier for THIS milestone may sign off.
        milestone.verifier.require_auth();

        if milestone.status != BountyMilestoneStatus::Submitted {
            panic_with_error!(&env, EscrowErrorExt3::MilestoneIsNotAwaitingVerification);
        }

        // Mark verified, then release the tranche to the solver.
        milestone.status = BountyMilestoneStatus::Verified;
        let amount = milestone.amount;
        let verifier = milestone.verifier.clone();
        let solver = escrow.seller.clone();

        let token_client = token::Client::new(&env, &escrow.token);
        token_client.transfer(&env.current_contract_address(), &solver, &amount);
        Self::record_bounty_disbursement(&env, escrow_id, amount);

        milestone.status = BountyMilestoneStatus::Paid;
        states.set(index, milestone);

        env.storage()
            .persistent()
            .set(&DataKey2::BountyMilestones(escrow_id), &states);
        env.storage().persistent().extend_ttl(
            &DataKey2::BountyMilestones(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_milestone_verified(&env, escrow_id, index, amount, verifier);

        // If every milestone is paid, the bounty is fully settled.
        let mut all_paid = true;
        let mut j: u32 = 0;
        while j < states.len() {
            if states.get(j).unwrap().status != BountyMilestoneStatus::Paid {
                all_paid = false;
                break;
            }
            j += 1;
        }
        if all_paid {
            escrow.status = EscrowStatus::Released;
            Self::record_status_history(&env, escrow_id, EscrowStatus::Released);
            Self::save_escrow(&env, escrow_id, &escrow);
        }

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// #376: Replace the designated verifier for a milestone. Callable only by
    /// the bounty creator (buyer), and only before the milestone has been
    /// submitted (i.e. while it is still Pending).
    pub fn replace_bounty_verifier(
        env: Env,
        buyer: Address,
        escrow_id: u32,
        index: u32,
        new_verifier: Address,
    ) {
        Self::require_not_paused(&env);
        buyer.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if escrow.buyer != buyer {
            panic_with_error!(&env, EscrowErrorExt3::OnlyBountyCreatorCanReplaceVerifier);
        }

        let mut states: Vec<BountyMilestone> = env
            .storage()
            .persistent()
            .get(&DataKey2::BountyMilestones(escrow_id))
            .expect("No milestones for this bounty");

        if index >= states.len() {
            panic_with_error!(&env, EscrowErrorExt::MilestoneIndexOutRange);
        }

        let mut milestone = states.get(index).unwrap();
        if milestone.status != BountyMilestoneStatus::Pending {
            panic_with_error!(&env, EscrowErrorExt3::VerifierCanOnlyBeReplacedBeforeMilestoneIsSubmitted);
        }

        let old_verifier = milestone.verifier.clone();
        milestone.verifier = new_verifier.clone();
        states.set(index, milestone);

        env.storage()
            .persistent()
            .set(&DataKey2::BountyMilestones(escrow_id), &states);
        env.storage().persistent().extend_ttl(
            &DataKey2::BountyMilestones(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_bounty_milestone_verifier_replaced(
            &env,
            escrow_id,
            index,
            old_verifier,
            new_verifier,
        );

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// #376: Read the milestone schedule for a milestone-gated bounty.
    pub fn get_bounty_milestones(env: Env, escrow_id: u32) -> Vec<BountyMilestone> {
        env.storage()
            .persistent()
            .get(&DataKey2::BountyMilestones(escrow_id))
            .expect("No milestones for this bounty")
    }

    // ── #361: Collateral Top-Up Mechanism ────────────────────────────────────

    /// Configure collateral health monitoring for an escrow.
    /// Sets the minimum collateral ratio (bps of escrow amount) and the oracle to use.
    /// Only the buyer can call this on an active escrow.
    pub fn set_collateral_health_config(
        env: Env,
        buyer: Address,
        escrow_id: u32,
        min_collateral_ratio_bps: u32,
        oracle: Address,
    ) {
        Self::require_not_paused(&env);
        buyer.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");
        if escrow.buyer != buyer {
            panic_with_error!(&env, EscrowErrorExt3::OnlyBuyerCanConfigureCollateralHealth);
        }
        if !Self::is_open_escrow_status(escrow.status) {
            panic_with_error!(&env, EscrowError::EscrowIsNotActive);
        }
        if min_collateral_ratio_bps == 0 || min_collateral_ratio_bps > 10_000 {
            panic_with_error!(&env, EscrowErrorExt3::MinCollateralRatioBpsOutOfRange);
        }
        env.storage().persistent().set(&DataKey2::CollateralMinRatioBps(escrow_id), &min_collateral_ratio_bps);
        env.storage().persistent().extend_ttl(&DataKey2::CollateralMinRatioBps(escrow_id), PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        env.storage().persistent().set(&DataKey2::CollateralOracle(escrow_id), &oracle);
        env.storage().persistent().extend_ttl(&DataKey2::CollateralOracle(escrow_id), PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Read-only collateral health status for a specific escrow.
    pub fn get_collateral_health_status(env: Env, escrow_id: u32) -> CollateralHealthStatus {
        Self::require_not_paused(&env);
        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        let min_ratio_bps: u32 = env
            .storage()
            .persistent()
            .get(&DataKey2::CollateralMinRatioBps(escrow_id))
            .expect("Collateral health not configured for this escrow");

        let oracle_addr: Address = env
            .storage()
            .persistent()
            .get(&DataKey2::CollateralOracle(escrow_id))
            .expect("Collateral oracle not configured");

        let collateral: i128 = env
            .storage()
            .persistent()
            .get(&DataKey::SellerCollateral(escrow_id))
            .unwrap_or(0);

        let oracle_client = oracle::OracleClient::new(&env, &oracle_addr);
        let price_data = oracle_client
            .lastprice(&escrow.token, &escrow.token)
            .unwrap_or(PriceData { price: 10_000_000, timestamp: env.ledger().timestamp() });

        let collateral_value = if price_data.price > 0 {
            (collateral * price_data.price) / 10_000_000
        } else {
            collateral
        };

        let health_ratio = if escrow.amount > 0 {
            ((collateral_value * 10_000) / escrow.amount) as u32
        } else {
            10_000u32
        };

        if health_ratio < min_ratio_bps {
            CollateralHealthStatus::UnderCollateralized
        } else {
            CollateralHealthStatus::Healthy
        }
    }

    /// Check collateral health via oracle. Returns current ratio in bps.
    /// Flags escrow as UnderCollateralized if ratio drops below threshold.
    /// Callable by anyone.
    pub fn check_collateral_health(env: Env, escrow_id: u32) -> u32 {
        Self::require_not_paused(&env);
        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        let min_ratio_bps: u32 = env
            .storage()
            .persistent()
            .get(&DataKey2::CollateralMinRatioBps(escrow_id))
            .expect("Collateral health not configured for this escrow");

        let oracle_addr: Address = env
            .storage()
            .persistent()
            .get(&DataKey2::CollateralOracle(escrow_id))
            .expect("Collateral oracle not configured");

        let collateral: i128 = env
            .storage()
            .persistent()
            .get(&DataKey::SellerCollateral(escrow_id))
            .unwrap_or(0);

        // Query oracle for collateral token price relative to escrow token
        let oracle_client = oracle::OracleClient::new(&env, &oracle_addr);
        let price_data = oracle_client
            .lastprice(&escrow.token, &escrow.token)
            .unwrap_or(PriceData { price: 10_000_000, timestamp: env.ledger().timestamp() });

        // current_ratio_bps = (collateral * price * 10000) / (escrow.amount * 10^7)
        let collateral_value = if price_data.price > 0 {
            (collateral * price_data.price) / 10_000_000
        } else {
            collateral
        };
        let current_ratio_bps = if escrow.amount > 0 {
            ((collateral_value * 10_000) / escrow.amount) as u32
        } else {
            10_000u32
        };

        if current_ratio_bps < min_ratio_bps {
            // Flag as under-collateralized if currently active
            if Self::is_open_escrow_status(escrow.status) {
                escrow.status = EscrowStatus::UnderCollateralized;
                Self::record_status_history(&env, escrow_id, EscrowStatus::UnderCollateralized);
                Self::save_escrow(&env, escrow_id, &escrow);
            }
            events::emit_collateral_health_alert(&env, escrow_id, current_ratio_bps, min_ratio_bps);
        } else if escrow.status == EscrowStatus::UnderCollateralized {
            // Restore to Active if health recovered
            escrow.status = EscrowStatus::Active;
            Self::record_status_history(&env, escrow_id, EscrowStatus::Active);
            Self::save_escrow(&env, escrow_id, &escrow);
        }

        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        current_ratio_bps
    }

    /// Collateral provider tops up collateral for an escrow.
    /// Clears UnderCollateralized flag if ratio is restored above threshold.
    pub fn top_up_collateral(env: Env, provider: Address, escrow_id: u32, amount: i128) {
        Self::require_not_paused(&env);
        provider.require_auth();

        if amount <= 0 {
            panic_with_error!(&env, EscrowErrorExt3::TopUpAmountMustBePositive);
        }

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if escrow.status != EscrowStatus::UnderCollateralized
            && !Self::is_open_escrow_status(escrow.status)
        {
            panic_with_error!(&env, EscrowErrorExt3::EscrowIsNotActiveOrUnderCollateralized);
        }

        let client = token::Client::new(&env, &escrow.token);
        client.transfer(&provider, &env.current_contract_address(), &amount);

        let key = DataKey::SellerCollateral(escrow_id);
        let current: i128 = env.storage().persistent().get(&key).unwrap_or(0);
        let new_collateral = current + amount;
        env.storage().persistent().set(&key, &new_collateral);
        env.storage().persistent().extend_ttl(&key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);

        escrow.extensions.collateral_amount = new_collateral;

        // Check if health is restored
        if escrow.status == EscrowStatus::UnderCollateralized {
            let min_ratio_bps: u32 = env
                .storage()
                .persistent()
                .get(&DataKey2::CollateralMinRatioBps(escrow_id))
                .unwrap_or(0);
            let current_ratio_bps = if escrow.amount > 0 {
                ((new_collateral * 10_000) / escrow.amount) as u32
            } else {
                10_000u32
            };
            if current_ratio_bps >= min_ratio_bps {
                escrow.status = EscrowStatus::Active;
                Self::record_status_history(&env, escrow_id, EscrowStatus::Active);
            }
        }

        Self::save_escrow(&env, escrow_id, &escrow);

        events::emit_collateral_deposited(&env, escrow_id, provider, amount);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    // ── #350: Multi-Party N-of-M Release Approval ────────────────────────────

    /// Configure N-of-M approval for an existing escrow.
    /// Only callable by the escrow buyer. Escrow must be Active.
    /// `approvers`: 2–10 distinct addresses that may approve fund release.
    /// `threshold`: minimum approvals required to trigger release (1 ≤ threshold ≤ approvers.len()).
    pub fn set_multiparty_approval(
        env: Env,
        buyer: Address,
        escrow_id: u32,
        approvers: Vec<Address>,
        threshold: u32,
    ) {
        Self::require_not_paused(&env);
        buyer.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if escrow.buyer != buyer {
            panic_with_error!(&env, EscrowErrorExt3::OnlyBuyerCanConfigureMultiPartyApproval);
        }

        if !Self::is_open_escrow_status(escrow.status) {
            panic_with_error!(&env, EscrowError::EscrowIsNotActive);
        }

        let count = approvers.len();
        if count < 2 || count > 10 {
            panic_with_error!(&env, EscrowErrorExt3::ApproversCountMustBeBetween2And10);
        }

        if threshold == 0 || threshold > count {
            panic_with_error!(&env, EscrowErrorExt3::ThresholdMustBeBetween1AndApproversCount);
        }

        let in_progress: Vec<Address> = env
            .storage()
            .persistent()
            .get(&DataKey2::ReleaseApprovals(escrow_id))
            .unwrap_or(Vec::new(&env));
        if !in_progress.is_empty() {
            panic_with_error!(&env, EscrowErrorExt3::CannotReconfigureApprovalsAlreadyProgress);
        }

        env.storage()
            .persistent()
            .set(&DataKey2::MultiPartyApprovers(escrow_id), &approvers);
        env.storage().persistent().extend_ttl(
            &DataKey2::MultiPartyApprovers(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        env.storage()
            .persistent()
            .set(&DataKey2::MultiPartyThreshold(escrow_id), &threshold);
        env.storage().persistent().extend_ttl(
            &DataKey2::MultiPartyThreshold(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        let empty_approvals: Vec<Address> = Vec::new(&env);
        env.storage()
            .persistent()
            .set(&DataKey2::ReleaseApprovals(escrow_id), &empty_approvals);
        env.storage().persistent().extend_ttl(
            &DataKey2::ReleaseApprovals(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Approver signs off on releasing the escrow funds.
    /// Callable by any address in the configured approvers list.
    /// When the approval count reaches the threshold, funds are automatically released.
    pub fn approve_release(env: Env, approver: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        approver.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if !Self::is_open_escrow_status(escrow.status) {
            panic_with_error!(&env, EscrowError::EscrowIsNotActive);
        }

        let approvers: Vec<Address> = env
            .storage()
            .persistent()
            .get(&DataKey2::MultiPartyApprovers(escrow_id))
            .expect("Multi-party approval not configured for this escrow");

        let mut is_authorized = false;
        for a in approvers.iter() {
            if a == approver {
                is_authorized = true;
                break;
            }
        }
        if !is_authorized {
            panic_with_error!(&env, EscrowErrorExt3::CallerIsNotAuthorizedApproverEscrow);
        }

        let mut approvals: Vec<Address> = env
            .storage()
            .persistent()
            .get(&DataKey2::ReleaseApprovals(escrow_id))
            .unwrap_or(Vec::new(&env));

        for a in approvals.iter() {
            if a == approver {
                panic_with_error!(&env, EscrowErrorExt3::ApproverHasAlreadyApprovedEscrow);
            }
        }

        approvals.push_back(approver.clone());
        let approvals_count = approvals.len();

        env.storage()
            .persistent()
            .set(&DataKey2::ReleaseApprovals(escrow_id), &approvals);
        env.storage().persistent().extend_ttl(
            &DataKey2::ReleaseApprovals(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        let threshold: u32 = env
            .storage()
            .persistent()
            .get(&DataKey2::MultiPartyThreshold(escrow_id))
            .expect("Threshold not configured");

        events::emit_multi_party_approval(&env, escrow_id, approver, approvals_count, threshold);

        if approvals_count >= threshold {
            let total = escrow.amount;
            Self::transfer_to_sellers(&env, &escrow, total, escrow_id);

            let collateral: i128 = env
                .storage()
                .persistent()
                .get(&DataKey::SellerCollateral(escrow_id))
                .unwrap_or(0);
            if collateral > 0 {
                let client = token::Client::new(&env, &escrow.token);
                client.transfer(
                    &env.current_contract_address(),
                    &escrow.seller,
                    &collateral,
                );
                events::emit_collateral_returned(&env, escrow_id, escrow.seller.clone(), collateral);
                env.storage()
                    .persistent()
                    .remove(&DataKey::SellerCollateral(escrow_id));
            }

            let mut released = escrow;
            released.status = EscrowStatus::Released;
            Self::record_status_history(&env, escrow_id, EscrowStatus::Released);
            Self::burn_receipt_if_exists(&env, escrow_id);

            Self::save_escrow(&env, escrow_id, &released);
        }

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }


    /// Get the current approval state for a multi-party escrow.
    pub fn get_release_approvals(env: Env, escrow_id: u32) -> Vec<Address> {
        env.storage()
            .persistent()
            .get(&DataKey2::ReleaseApprovals(escrow_id))
            .unwrap_or(Vec::new(&env))
    }

    /// Returns the multi-party approval configuration for an escrow: (approvers, threshold).
    /// Returns None if `set_multiparty_approval` has never been called for this escrow.
    pub fn get_multiparty_config(env: Env, escrow_id: u32) -> Option<(Vec<Address>, u32)> {
        let approvers: Vec<Address> = env
            .storage()
            .persistent()
            .get(&DataKey2::MultiPartyApprovers(escrow_id))?;
        let threshold: u32 = env
            .storage()
            .persistent()
            .get(&DataKey2::MultiPartyThreshold(escrow_id))?;
        Some((approvers, threshold))
    }

    // ── #353: Time-Locked Staged Release ─────────────────────────────────────

    /// Create an escrow with a staged release schedule.
    ///
    /// Funds are locked in the contract and released in tranches according to
    /// `schedule`, where each `ReleaseTranche` specifies an `unlock_at` timestamp
    /// and an `amount`. The sum of all tranche amounts must equal the total held.
    ///
    /// Beneficiary (seller) calls `claim_scheduled_release` after each tranche's
    /// `unlock_at` to receive that tranche's funds.
    pub fn create_escrow_with_schedule(
        env: Env,
        buyer: Address,
        seller: Address,
        arbiter: Address,
        token: Address,
        deadline: u64,
        schedule: Vec<ReleaseTranche>,
    ) -> u32 {
        Self::require_not_paused(&env);
        buyer.require_auth();

        if schedule.is_empty() {
            panic_with_error!(&env, EscrowErrorExt3::ReleaseScheduleMustContainAtLeastOneTranche);
        }

        let now = env.ledger().timestamp();
        let mut total: i128 = 0;
        let mut stored_schedule = Vec::new(&env);
        for i in 0..schedule.len() {
            let tranche = schedule.get(i).unwrap();
            if tranche.amount <= 0 {
                panic_with_error!(&env, EscrowErrorExt3::EachTrancheAmountMustBePositive);
            }
            if tranche.unlock_at <= now {
                panic_with_error!(&env, EscrowErrorExt4::EachTrancheUnlockAtMustBeFuture);
            }
            total += tranche.amount;
            stored_schedule.push_back(ReleaseTranche {
                unlock_at: tranche.unlock_at,
                amount: tranche.amount,
                claimed: false,
            });
        }

        let request = EscrowCreateRequest {
            seller: seller.clone(),
            arbiter,
            amount: total,
            token,
            deadline,
            metadata_hash: None,
            sellers: Vec::new(&env),
            auto_renew: false,
            renewal_count: 0,
            buyer_inactivity_secs: 0,
            min_lock_until: None,
            release_base: None,
            release_quote: None,
            release_comparison: None,
            release_threshold_price: None,
            arbiter_fee_bps: None,
            dispute_default_winner: None,
            auto_renew_max_renewals: None,

            auto_renew_interval_ledgers: None,
        };

        let escrow_id = Self::create_escrow_core(&env, &buyer, request);

        env.storage()
            .persistent()
            .set(&DataKey2::ReleaseSchedule(escrow_id), &stored_schedule);
        env.storage().persistent().extend_ttl(
            &DataKey2::ReleaseSchedule(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        env.storage()
            .persistent()
            .set(&DataKey2::ReleasedIndex(escrow_id), &0u32);
        env.storage().persistent().extend_ttl(
            &DataKey2::ReleasedIndex(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);

        escrow_id
    }

    /// Claim the next available tranche(s) from a staged release schedule.
    ///
    /// Callable by the beneficiary (seller). Iterates from the current
    /// `ReleasedIndex` and transfers every tranche whose `unlock_at` has elapsed.
    /// Skips tranches that have already been claimed. Emits
    /// `ScheduledReleaseExecuted` for each tranche transferred.
    pub fn claim_scheduled_release(env: Env, beneficiary: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        beneficiary.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if escrow.seller != beneficiary {
            panic_with_error!(&env, EscrowErrorExt4::OnlyBeneficiarySellerCanClaimScheduledReleases);
        }

        if !Self::is_open_escrow_status(escrow.status) && escrow.status != EscrowStatus::PartiallyReleased {
            panic_with_error!(&env, EscrowErrorExt4::EscrowIsNotClaimableState);
        }

        let mut schedule: Vec<ReleaseTranche> = env
            .storage()
            .persistent()
            .get(&DataKey2::ReleaseSchedule(escrow_id))
            .expect("No release schedule found for this escrow");

        let mut released_index: u32 = env
            .storage()
            .persistent()
            .get(&DataKey2::ReleasedIndex(escrow_id))
            .unwrap_or(0);

        let now = env.ledger().timestamp();
        let token_client = token::Client::new(&env, &escrow.token);
        let mut claimed_any = false;
        let total_tranches = schedule.len();

        loop {
            if released_index >= total_tranches {
                break;
            }
            let mut tranche = schedule.get(released_index).unwrap();
            if tranche.unlock_at > now {
                break;
            }
            if tranche.claimed {
                released_index += 1;
                continue;
            }

            token_client.transfer(
                &env.current_contract_address(),
                &beneficiary,
                &tranche.amount,
            );
            tranche.claimed = true;
            schedule.set(released_index, tranche.clone());

            let remaining_tranches = total_tranches - released_index - 1;
            events::emit_scheduled_release_executed(
                &env,
                escrow_id,
                released_index,
                tranche.amount,
                remaining_tranches,
            );

            released_index += 1;
            claimed_any = true;
        }

        if !claimed_any {
            panic_with_error!(&env, EscrowErrorExt4::NoTranchesAreCurrentlyClaimable);
        }

        env.storage()
            .persistent()
            .set(&DataKey2::ReleasedIndex(escrow_id), &released_index);
        env.storage()
            .persistent()
            .set(&DataKey2::ReleaseSchedule(escrow_id), &schedule);
        env.storage().persistent().extend_ttl(
            &DataKey2::ReleaseSchedule(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        env.storage().persistent().extend_ttl(
            &DataKey2::ReleasedIndex(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        // If all tranches have been claimed, mark the escrow as Released
        if released_index >= total_tranches {
            let mut updated_escrow = escrow.clone();
            updated_escrow.status = EscrowStatus::Released;
            Self::record_status_history(&env, escrow_id, EscrowStatus::Released);
            Self::burn_receipt_if_exists(&env, escrow_id);
            Self::save_escrow(&env, escrow_id, &updated_escrow);
        } else {
            let mut updated_escrow = escrow.clone();
            updated_escrow.status = EscrowStatus::PartiallyReleased;
            Self::record_status_history(&env, escrow_id, EscrowStatus::PartiallyReleased);
            Self::save_escrow(&env, escrow_id, &updated_escrow);
        }

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Claim one specific scheduled tranche by index.
    pub fn claim_scheduled_tranche(env: Env, beneficiary: Address, escrow_id: u32, tranche_index: u32) {
        Self::require_not_paused(&env);
        beneficiary.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if escrow.seller != beneficiary {
            panic_with_error!(&env, EscrowErrorExt4::OnlyBeneficiarySellerCanClaimScheduledReleases);
        }
        if !Self::is_open_escrow_status(escrow.status) && escrow.status != EscrowStatus::PartiallyReleased {
            panic_with_error!(&env, EscrowErrorExt4::EscrowIsNotClaimableState);
        }

        let mut schedule: Vec<ReleaseTranche> = env
            .storage()
            .persistent()
            .get(&DataKey2::ReleaseSchedule(escrow_id))
            .expect("No release schedule found for this escrow");
        let total_tranches = schedule.len();
        if tranche_index >= total_tranches {
            panic_with_error!(&env, EscrowError::InvalidTrancheIndex);
        }

        let mut tranche = schedule.get(tranche_index).unwrap();
        if tranche.claimed {
            panic_with_error!(&env, EscrowError::TrancheAlreadyClaimed);
        }
        if tranche.unlock_at > env.ledger().timestamp() {
            panic_with_error!(&env, EscrowErrorExt4::NoTranchesAreCurrentlyClaimable);
        }

        let token_client = token::Client::new(&env, &escrow.token);
        token_client.transfer(&env.current_contract_address(), &beneficiary, &tranche.amount);

        tranche.claimed = true;
        schedule.set(tranche_index, tranche.clone());
        env.storage()
            .persistent()
            .set(&DataKey2::ReleaseSchedule(escrow_id), &schedule);
        env.storage().persistent().extend_ttl(
            &DataKey2::ReleaseSchedule(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        let mut claimed_count = 0u32;
        for i in 0..total_tranches {
            if schedule.get(i).unwrap().claimed {
                claimed_count += 1;
            }
        }
        let remaining_tranches = total_tranches - claimed_count;
        env.storage()
            .persistent()
            .set(&DataKey2::ReleasedIndex(escrow_id), &claimed_count);
        env.storage().persistent().extend_ttl(
            &DataKey2::ReleasedIndex(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        let mut updated_escrow = escrow.clone();
        updated_escrow.status = if remaining_tranches == 0 {
            Self::burn_receipt_if_exists(&env, escrow_id);
            EscrowStatus::Released
        } else {
            EscrowStatus::PartiallyReleased
        };
        Self::save_escrow(&env, escrow_id, &updated_escrow);

        events::emit_scheduled_release_executed(
            &env,
            escrow_id,
            tranche_index,
            tranche.amount,
            remaining_tranches,
        );

        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Read the release schedule for a staged-release escrow.
    pub fn get_release_schedule(env: Env, escrow_id: u32) -> Vec<ReleaseTranche> {
        env.storage()
            .persistent()
            .get(&DataKey2::ReleaseSchedule(escrow_id))
            .unwrap_or(Vec::new(&env))
    }

    /// Read how many tranches have already been claimed.
    pub fn get_released_index(env: Env, escrow_id: u32) -> u32 {
        env.storage()
            .persistent()
            .get(&DataKey2::ReleasedIndex(escrow_id))
            .unwrap_or(0)
    }

    // ── Keeper: Merchant Response Reminders ──────────────────────────────────

    /// Keeper function — scan a batch of escrow IDs and emit a
    /// [`MerchantResponseDue`] event for every escrow that has a pending
    /// partial-release request whose `response_deadline` falls within the
    /// configured reminder window.
    ///
    /// # Rules
    /// * Batch size is capped at `MAX_REMINDER_BATCH_SIZE` (default 50).
    /// * At most **one** reminder per request_id is ever emitted (de-duplication
    ///   via `DataKey3::ReminderSent`).
    /// * Escrows that have already been resolved / are terminal are silently
    ///   skipped — no error.
    /// * Escrows with no pending request are silently skipped.
    /// * Callable by **anyone** — no auth required (permissionless keeper).
    pub fn emit_response_reminders(env: Env, escrow_ids: Vec<u32>) {
        Self::require_not_paused(&env);

        if escrow_ids.len() > MAX_REMINDER_BATCH_SIZE {
            panic_with_error!(&env, EscrowErrorExt5::ReminderBatchTooLarge);
        }

        let reminder_window: u64 = env
            .storage()
            .instance()
            .get(&DataKey3::ReminderWindowSeconds)
            .unwrap_or(DEFAULT_REMINDER_WINDOW_SECONDS);

        let now = env.ledger().timestamp();

        for escrow_id in escrow_ids.iter() {
            // Load the escrow; silently skip if it doesn't exist.
            let escrow: Escrow = match env
                .storage()
                .persistent()
                .get(&DataKey::Escrow(escrow_id))
            {
                Some(e) => e,
                None => continue,
            };

            // Skip terminal escrows — nothing to remind about.
            if Self::is_terminal_escrow_status(escrow.status) {
                continue;
            }

            // Load the pending partial-release request; skip if absent.
            let request: PartialReleaseRequest = match env
                .storage()
                .persistent()
                .get(&DataKey::PendingPartialRelease(escrow_id))
            {
                Some(r) => r,
                None => continue,
            };

            // Skip if the deadline has already passed — it's too late to remind.
            if now >= request.response_deadline {
                continue;
            }

            // Only remind when we're inside the reminder window.
            // i.e.  response_deadline - reminder_window <= now < response_deadline
            if now < request.response_deadline.saturating_sub(reminder_window) {
                continue;
            }

            // De-duplicate: skip if we already emitted a reminder for this
            // specific request_id on this escrow.
            let already_sent: u64 = env
                .storage()
                .persistent()
                .get(&DataKey3::ReminderSent(escrow_id))
                .unwrap_or(0);

            if already_sent == request.request_id {
                continue;
            }

            // Mark reminder as sent before emitting (prevents re-entry).
            env.storage()
                .persistent()
                .set(&DataKey3::ReminderSent(escrow_id), &request.request_id);
            env.storage().persistent().extend_ttl(
                &DataKey3::ReminderSent(escrow_id),
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );

            events::emit_merchant_response_due(
                &env,
                escrow_id,
                request.request_id,
                escrow.seller,
                request.response_deadline,
                now,
            );
        }

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Returns the request_id for which a `MerchantResponseDue` reminder was
    /// last sent on `escrow_id`, or `0` if no reminder has been sent yet.
    pub fn get_reminder_sent(env: Env, escrow_id: u32) -> u64 {
        env.storage()
            .persistent()
            .get(&DataKey3::ReminderSent(escrow_id))
            .unwrap_or(0)
    }

    // ── Buyer Unilateral Deadline Extension ───────────────────────────────────

    /// Let the **buyer** extend the escrow deadline in one step without going
    /// through the two-party amendment flow.
    ///
    /// Because extending a deadline only benefits the seller (more time to
    /// deliver), the seller's consent is not required.
    ///
    /// # Rules
    /// * Caller must be the escrow buyer.
    /// * `new_deadline` must be strictly after the current deadline **and**
    ///   after `now`.
    /// * The extension (`new_deadline - current_deadline`) must not exceed
    ///   the configured cap (`DataKey3::MaxDeadlineExtensionSeconds`,
    ///   default 30 days).
    /// * Rejected if the escrow is in an active dispute
    ///   (`Disputed` / `PartiallyDisputed`).
    /// * Rejected if the escrow is in a terminal state.
    pub fn extend_deadline(env: Env, buyer: Address, escrow_id: u32, new_deadline: u64) {
        Self::require_not_paused(&env);
        buyer.require_auth();

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        // Auth: only the buyer may call this unilateral path.
        if buyer != escrow.buyer {
            panic_with_error!(&env, EscrowErrorExt5::OnlyBuyerCanExtendDeadline);
        }

        Self::require_not_on_force_majeure_hold(&env, escrow_id);

        // Reject terminal escrows.
        if Self::is_terminal_escrow_status(escrow.status) {
            panic_with_error!(&env, EscrowErrorExt::EscrowAlreadyTerminal);
        }

        // Reject during active disputes — deadline semantics change under dispute.
        if escrow.status == EscrowStatus::Disputed
            || escrow.status == EscrowStatus::PartiallyDisputed
        {
            panic_with_error!(&env, EscrowErrorExt5::CannotExtendDeadlineDuringDispute);
        }

        let now = env.ledger().timestamp();

        // new_deadline must be strictly in the future.
        if new_deadline <= now {
            panic_with_error!(&env, EscrowErrorExt5::NewDeadlineMustBeInFuture);
        }

        // new_deadline must be strictly after the current deadline (never move earlier).
        if new_deadline <= escrow.deadline {
            panic_with_error!(&env, EscrowErrorExt5::NewDeadlineMustBeInFuture);
        }

        // Enforce the extension cap.
        let max_extension: u64 = env
            .storage()
            .instance()
            .get(&DataKey3::MaxDeadlineExtensionSeconds)
            .unwrap_or(DEFAULT_MAX_DEADLINE_EXTENSION_SECONDS);

        let extension_amount = new_deadline - escrow.deadline;
        if extension_amount > max_extension {
            panic_with_error!(&env, EscrowErrorExt5::DeadlineExtensionExceedsCap);
        }

        let old_deadline = escrow.deadline;
        escrow.deadline = new_deadline;

        Self::save_escrow(&env, escrow_id, &escrow);

        events::emit_deadline_extended_by_buyer(
            &env,
            escrow_id,
            buyer,
            old_deadline,
            new_deadline,
            now,
        );

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    // ── Admin: configure reminder window and deadline extension cap ───────────

    /// Set the keeper reminder window in seconds.
    /// Reminders are emitted when `now >= response_deadline - window`.
    /// Callable by admin only.
    pub fn set_reminder_window(env: Env, admin: Address, window_seconds: u64) {
        Self::require_not_paused(&env);
        Self::require_admin(&env, &admin);

        if window_seconds == 0 {
            panic_with_error!(&env, EscrowErrorExt::TimeoutMustBePositive);
        }

        env.storage()
            .instance()
            .set(&DataKey3::ReminderWindowSeconds, &window_seconds);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Read the currently configured reminder window in seconds.
    pub fn get_reminder_window(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&DataKey3::ReminderWindowSeconds)
            .unwrap_or(DEFAULT_REMINDER_WINDOW_SECONDS)
    }

    /// Set the maximum single-call deadline extension (seconds) that the buyer
    /// is permitted to apply via `extend_deadline`.
    /// Callable by admin only.
    pub fn set_max_deadline_extension(env: Env, admin: Address, max_seconds: u64) {
        Self::require_not_paused(&env);
        Self::require_admin(&env, &admin);

        if max_seconds == 0 {
            panic_with_error!(&env, EscrowErrorExt::TimeoutMustBePositive);
        }

        env.storage()
            .instance()
            .set(&DataKey3::MaxDeadlineExtensionSeconds, &max_seconds);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Read the currently configured maximum deadline extension in seconds.
    pub fn get_max_deadline_extension(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&DataKey3::MaxDeadlineExtensionSeconds)
            .unwrap_or(DEFAULT_MAX_DEADLINE_EXTENSION_SECONDS)
    }

    // -------------------------------------------------------------------------
    // Mutual force-majeure hold
    // -------------------------------------------------------------------------

    /// Place an escrow on a mutual force-majeure hold. Both the buyer and the
    /// seller must authorize the call. While held, the auto-release, inactivity
    /// and dispute timeout clocks do not advance. The hold freezes the clock for
    /// at most the admin-configured cap (`MaxForceMajeureHoldSeconds`).
    pub fn place_force_majeure_hold(env: Env, buyer: Address, seller: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        buyer.require_auth();
        seller.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if buyer != escrow.buyer || seller != escrow.seller {
            panic_with_error!(&env, EscrowErrorExt8::OnlyEscrowPartiesCanPlaceForceMajeureHold);
        }
        if Self::is_terminal_escrow_status(escrow.status) {
            panic_with_error!(&env, EscrowErrorExt::EscrowAlreadyTerminal);
        }
        if env
            .storage()
            .persistent()
            .has(&DataKey3::ForceMajeureHold(escrow_id))
        {
            panic_with_error!(&env, EscrowErrorExt8::ForceMajeureHoldAlreadyActive);
        }

        let max_hold: u64 = env
            .storage()
            .instance()
            .get(&DataKey3::MaxForceMajeureHoldSeconds)
            .unwrap_or(DEFAULT_MAX_FORCE_MAJEURE_HOLD_SECONDS);
        let now = env.ledger().timestamp();
        let hold = ForceMajeureHold {
            started_at: now,
            max_end: now.saturating_add(max_hold),
        };

        env.storage()
            .persistent()
            .set(&DataKey3::ForceMajeureHold(escrow_id), &hold);
        env.storage().persistent().extend_ttl(
            &DataKey3::ForceMajeureHold(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_force_majeure_hold_started(&env, escrow_id, now, hold.max_end);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// End an active force-majeure hold. Either the buyer or the seller may end it.
    /// Every frozen deadline (escrow deadline, inactivity clock, dispute clock and
    /// pending deadline proposals) is extended by the time the hold was active.
    /// If the hold outlived its cap, only the capped duration is applied.
    pub fn end_force_majeure_hold(env: Env, caller: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        caller.require_auth();

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if caller != escrow.buyer && caller != escrow.seller {
            panic_with_error!(&env, EscrowErrorExt8::OnlyBuyerOrSellerCanEndForceMajeureHold);
        }

        if !env
            .storage()
            .persistent()
            .has(&DataKey3::ForceMajeureHold(escrow_id))
        {
            panic_with_error!(&env, EscrowErrorExt8::NoActiveForceMajeureHold);
        }

        let held = Self::force_majeure_held_seconds(&env, escrow_id);
        Self::shift_deadlines_after_hold(&env, escrow_id, &mut escrow, held);
        env.storage()
            .persistent()
            .remove(&DataKey3::ForceMajeureHold(escrow_id));
        Self::save_escrow(&env, escrow_id, &escrow);

        events::emit_force_majeure_hold_ended(&env, escrow_id, env.ledger().timestamp(), held);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Admin sets the maximum length (seconds) of a single force-majeure hold.
    pub fn set_max_force_majeure_hold(env: Env, admin: Address, max_seconds: u64) {
        Self::require_not_paused(&env);
        Self::require_admin(&env, &admin);

        if max_seconds == 0 {
            panic_with_error!(&env, EscrowErrorExt::TimeoutMustBePositive);
        }

        env.storage()
            .instance()
            .set(&DataKey3::MaxForceMajeureHoldSeconds, &max_seconds);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Read the configured maximum length (seconds) of a force-majeure hold.
    pub fn get_max_force_majeure_hold(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&DataKey3::MaxForceMajeureHoldSeconds)
            .unwrap_or(DEFAULT_MAX_FORCE_MAJEURE_HOLD_SECONDS)
    }

    // --- Internal Helpers ---

    fn require_not_paused(env: &Env) {
        if env
            .storage()
            .instance()
            .get(&DataKey::Paused)
            .unwrap_or(false)
        {
            panic_with_error!(&env, EscrowErrorExt4::ContractIsPaused);
        }
        if ahjoor_common::pause_registry::is_globally_paused(
            env,
            env.storage().instance().get(&DataKey3::PauseRegistry),
        ) {
            panic_with_error!(&env, EscrowErrorExt4::ContractIsPaused);
        }
    }

    fn require_or_bootstrap_admin(env: &Env, admin: &Address) {
        admin.require_auth();
        if let Some(stored_admin) = env
            .storage()
            .instance()
            .get::<DataKey, Address>(&DataKey::Admin)
        {
            if stored_admin != *admin {
                panic_with_error!(&env, EscrowErrorExt4::OnlyAdminCanPauseContract);
            }
        } else {
            env.storage().instance().set(&DataKey::Admin, admin);
        }
    }

    fn require_admin(env: &Env, admin: &Address) {
        admin.require_auth();
        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Admin not set");
        if stored_admin != *admin {
            panic_with_error!(&env, EscrowErrorExt4::OnlyAdminCanResumeContract);
        }
    }

    /// #574: Append a status transition to an escrow's bounded on-chain history,
    /// pruning the oldest entry once the cap is reached.
    fn record_status_history(env: &Env, escrow_id: u32, status: EscrowStatus) {
        let key = DataKey2::EscrowStatusHistory(escrow_id);
        let mut history: Vec<(EscrowStatus, u64)> = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or(Vec::new(env));
        if history.len() >= MAX_STATUS_HISTORY_ENTRIES {
            history.remove(0);
        }
        history.push_back((status, env.ledger().timestamp()));
        env.storage().persistent().set(&key, &history);
        env.storage().persistent().extend_ttl(
            &key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
    }

    /// #578: Check if a status is a dispute-related status that should be tracked in the active dispute count.
    fn is_dispute_status(status: EscrowStatus) -> bool {
        matches!(
            status,
            EscrowStatus::Disputed | EscrowStatus::PartiallyDisputed | EscrowStatus::AwaitingBuyerVetoDecision
        )
    }

    /// #578: Increment the active dispute count when an escrow enters a disputed state.
    fn increment_dispute_count(env: &Env) {
        let key = DataKey2::ActiveDisputeCount;
        let current: u32 = env
            .storage()
            .instance()
            .get(&key)
            .unwrap_or(0);
        env.storage()
            .instance()
            .set(&key, &(current + 1));
        env.storage().instance().extend_ttl(
            INSTANCE_LIFETIME_THRESHOLD,
            INSTANCE_BUMP_AMOUNT,
        );
    }

    /// #578: Decrement the active dispute count when an escrow exits a disputed state.
    fn decrement_dispute_count(env: &Env) {
        let key = DataKey2::ActiveDisputeCount;
        let current: u32 = env
            .storage()
            .instance()
            .get(&key)
            .unwrap_or(0);
        if current > 0 {
            env.storage()
                .instance()
                .set(&key, &(current - 1));
            env.storage().instance().extend_ttl(
                INSTANCE_LIFETIME_THRESHOLD,
                INSTANCE_BUMP_AMOUNT,
            );
        }
    }

    /// #578: Update the active dispute count when an escrow status changes.
    /// Call this whenever escrow.status is updated.
    /// #1255: also maintains the per-buyer open dispute count for `buyer`.
    fn update_dispute_count(env: &Env, buyer: &Address, old_status: EscrowStatus, new_status: EscrowStatus) {
        let was_disputed = Self::is_dispute_status(old_status);
        let is_disputed = Self::is_dispute_status(new_status);

        if !was_disputed && is_disputed {
            Self::increment_dispute_count(env);
            Self::adjust_buyer_open_dispute_count(env, buyer, true);
        } else if was_disputed && !is_disputed {
            Self::decrement_dispute_count(env);
            Self::adjust_buyer_open_dispute_count(env, buyer, false);
        }
    }

    /// #1255: Number of open (dispute-state) escrows currently held by `buyer`.
    fn buyer_open_dispute_count(env: &Env, buyer: &Address) -> u32 {
        env.storage()
            .persistent()
            .get(&DataKey3::BuyerOpenDisputeCount(buyer.clone()))
            .unwrap_or(0)
    }

    /// #1255: Increment or decrement a buyer's open dispute count (saturating at zero).
    fn adjust_buyer_open_dispute_count(env: &Env, buyer: &Address, increment: bool) {
        let key = DataKey3::BuyerOpenDisputeCount(buyer.clone());
        let current = Self::buyer_open_dispute_count(env, buyer);
        let updated = if increment {
            current + 1
        } else {
            current.saturating_sub(1)
        };
        if updated == 0 {
            env.storage().persistent().remove(&key);
        } else {
            env.storage().persistent().set(&key, &updated);
            env.storage().persistent().extend_ttl(
                &key,
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );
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
                panic_with_error!(&env, EscrowErrorExt2::TokenNotAllowed);
            }
        } else {
            // Fall back to internal allowlist if it has been activated
            let allowlist_active: bool = env
                .storage()
                .instance()
                .get(&DataKey2::AllowlistActivated)
                .unwrap_or(false);
            if allowlist_active {
                let is_allowed: bool = env
                    .storage()
                    .instance()
                    .get(&DataKey::AllowedToken(token.clone()))
                    .unwrap_or(false);
                if !is_allowed {
                    panic_with_error!(&env, EscrowErrorExt2::TokenNotAllowed);
                }
            }
            // If allowlist not activated → allow all tokens (backward compatibility)
        }
    }

    /// Panics with `err` unless `admin` is the stored contract admin.
    fn require_stored_admin(env: &Env, admin: &Address, err: EscrowErrorExt6) {
        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Not initialized");
        if admin != &stored_admin {
            panic_with_error!(env, err);
        }
    }

    /// #1248: Pays `amount` of `escrow.token` to `recipient`. If the seller has a
    /// preferred payout token and a swap router is configured, the payout is swapped
    /// under a slippage guard. Any swap failure (router revert, pair no longer
    /// allowlisted, output below minimum) falls back to paying `escrow.token`.
    /// Either outcome emits an event.
    fn pay_seller_share(env: &Env, escrow: &Escrow, escrow_id: u32, recipient: &Address, amount: i128) {
        let escrow_token = token::Client::new(env, &escrow.token);
        let this = env.current_contract_address();

        let preferred: Option<Address> = env
            .storage()
            .persistent()
            .get(&DataKey3::PreferredPayoutToken(escrow_id));
        let router: Option<Address> = env.storage().instance().get(&DataKey3::SwapRouter);
        let (output_token, router) = match (preferred, router) {
            (Some(output_token), Some(router)) => (output_token, router),
            _ => {
                escrow_token.transfer(&this, recipient, &amount);
                return;
            }
        };

        // Swap-pair allowlist is re-checked at release time, since it may have changed
        // since the seller set the preference. A pair cap tightens the global cap (as in payments).
        let mut max_bps: u32 = env
            .storage()
            .instance()
            .get(&DataKey3::MaxSwapSlippageBps)
            .unwrap_or(0);
        let pair_allowed = match env
            .storage()
            .instance()
            .get::<DataKey, Address>(&DataKey::TokenWhitelistContract)
        {
            Some(wl_addr) => {
                let wl = TokenWhitelistClient::new(env, &wl_addr);
                if wl.is_swap_pair_allowed(&escrow.token, &output_token) {
                    if let Some(pair_max) = wl.get_swap_pair_max_slippage(&escrow.token, &output_token) {
                        if pair_max < max_bps {
                            max_bps = pair_max;
                        }
                    }
                    true
                } else {
                    false
                }
            }
            None => false,
        };
        if !pair_allowed {
            Self::fall_back_payout(env, escrow, escrow_id, recipient, amount, "SwapPairNotAllowed");
            return;
        }

        let min_output = amount * (10_000 - max_bps as i128) / 10_000;
        // Allowance lets the router pull exactly `amount`; it is cleared on fallback.
        let expiry = env.ledger().sequence() + 1;
        escrow_token.approve(&this, &router, &amount, &expiry);

        let router_client = swap_router::SwapRouterClient::new(env, &router);
        match router_client.try_swap(&this, &escrow.token, &output_token, &amount, &min_output, recipient) {
            Ok(Ok(output_amount)) => {
                // The router is trusted to enforce `min_output`; a violation means it is
                // misbehaving and has already paid out, so abort the whole release.
                if output_amount < min_output {
                    panic!("Swap output below minimum");
                }
                events::emit_payout_swapped(
                    env,
                    escrow_id,
                    recipient.clone(),
                    escrow.token.clone(),
                    output_token,
                    amount,
                    output_amount,
                );
            }
            _ => {
                escrow_token.approve(&this, &router, &0, &expiry);
                Self::fall_back_payout(env, escrow, escrow_id, recipient, amount, "SwapFailed");
            }
        }
    }

    /// #1248: Pays the original escrow token and emits a fallback event with `reason`.
    fn fall_back_payout(
        env: &Env,
        escrow: &Escrow,
        escrow_id: u32,
        recipient: &Address,
        amount: i128,
        reason: &str,
    ) {
        token::Client::new(env, &escrow.token).transfer(
            &env.current_contract_address(),
            recipient,
            &amount,
        );
        events::emit_payout_swap_fallback(
            env,
            escrow_id,
            recipient.clone(),
            escrow.token.clone(),
            amount,
            Symbol::new(env, reason),
        );
    }

    fn require_unlocked(env: &Env, escrow: &Escrow) {
        if let Some(lock_until) = escrow.extensions.min_lock_until {
            if env.ledger().timestamp() < lock_until {
                panic_with_error!(&env, EscrowErrorExt4::EscrowStillLocked);
            }
        }
    }

    fn transfer_to_buyers(env: &Env, escrow: &Escrow, total: i128, escrow_id: u32) {
        let client = token::Client::new(env, &escrow.token);
        let buyers_opt: Option<Vec<Address>> = env
            .storage()
            .persistent()
            .get(&DataKey2::MultiBuyerList(escrow_id));
        let shares_opt: Option<Map<Address, i128>> = env
            .storage()
            .persistent()
            .get(&DataKey2::BuyerShares(escrow_id));

        if buyers_opt.is_none() || shares_opt.is_none() {
            client.transfer(&env.current_contract_address(), &escrow.buyer, &total);
            return;
        }

        let buyers = buyers_opt.unwrap();
        let shares = shares_opt.unwrap();
        if buyers.is_empty() || total <= 0 {
            return;
        }

        let mut total_shares: i128 = 0;
        for i in 0..buyers.len() {
            let buyer = buyers.get(i).unwrap();
            total_shares += shares.get(buyer).unwrap_or(0);
        }
        if total_shares <= 0 {
            client.transfer(&env.current_contract_address(), &escrow.buyer, &total);
            return;
        }

        let mut distributed: i128 = 0;
        for i in 1..buyers.len() {
            let buyer = buyers.get(i).unwrap();
            let share = shares.get(buyer.clone()).unwrap_or(0);
            let payout = (total * share) / total_shares;
            if payout > 0 {
                client.transfer(&env.current_contract_address(), &buyer, &payout);
            }
            distributed += payout;
        }

        let first_buyer = buyers.get(0).unwrap();
        let first_payout = total - distributed;
        if first_payout > 0 {
            client.transfer(&env.current_contract_address(), &first_buyer, &first_payout);
        }
    }

    fn transfer_to_sellers(env: &Env, escrow: &Escrow, total: i128, escrow_id: u32) {
        let client = token::Client::new(env, &escrow.token);
        if escrow.sellers.len() <= 1 {
            // Pay current receipt holder if present, otherwise seller
            let recipient = Self::get_receipt_holder(env, escrow_id).unwrap_or(escrow.seller.clone());
            Self::pay_seller_share(env, escrow, escrow_id, &recipient, total);
            events::emit_escrow_released(env, escrow_id, recipient.clone(), total);
            return;
        }

        // Multi-seller distribution (#317)
        let mut distributions: Vec<(Address, i128)> = Vec::new(env);
        let mut distributed: i128 = 0;
        
        for i in 1..escrow.sellers.len() {
            let (addr, bps) = escrow.sellers.get(i).unwrap();
            let share = (total * bps as i128) / 10_000;
            if share > 0 {
                // Check for delegation (#317)
                let recipient = env
                    .storage()
                    .persistent()
                    .get::<_, Address>(&DataKey2::SellerShareDelegate(escrow_id, addr.clone()))
                    .unwrap_or(addr.clone());
                
                client.transfer(&env.current_contract_address(), &recipient, &share);
                distributions.push_back((recipient, share));
            }
            distributed += share;
        }

        let first_share = total - distributed;
        if first_share > 0 {
            let (first_addr, _) = escrow.sellers.get(0).unwrap();
            // Check for delegation (#317)
            let recipient = env
                .storage()
                .persistent()
                .get::<_, Address>(&DataKey2::SellerShareDelegate(escrow_id, first_addr.clone()))
                .unwrap_or(first_addr.clone());
            
            // #1248: the primary seller's share is the one eligible for a preferred-token swap.
            Self::pay_seller_share(env, escrow, escrow_id, &recipient, first_share);
            distributions.push_back((recipient, first_share));
        }
        
        events::emit_multi_seller_escrow_released(env, escrow_id, distributions);
    }

    fn get_oracle_price(env: &Env, base: &Address, quote: &Address) -> PriceData {
        let oracle_addr: Address = env
            .storage()
            .instance()
            .get(&DataKey::OracleAddress)
            .expect("Oracle not configured");
        let max_oracle_age: u64 = env
            .storage()
            .instance()
            .get(&DataKey::MaxOracleAge)
            .unwrap_or(DEFAULT_MAX_ORACLE_AGE_SECONDS);

        let oracle_client = oracle::OracleClient::new(env, &oracle_addr);
        let price_data = oracle_client
            .lastprice(base, quote)
            .expect("Oracle price unavailable");

        let age = env.ledger().timestamp().saturating_sub(price_data.timestamp);
        if age > max_oracle_age {
            panic_with_error!(&env, EscrowErrorExt4::OraclePriceIsStale);
        }
        if price_data.price <= 0 {
            panic_with_error!(&env, EscrowErrorExt4::InvalidOraclePrice);
        }

        price_data
    }

    fn effective_arbiter_fee_bps(env: &Env, escrow: &Escrow) -> u32 {
        escrow.extensions.arbiter_fee_bps.unwrap_or(
            env.storage()
                .instance()
                .get(&DataKey::DefaultArbiterFeeBps)
                .unwrap_or(0),
        )
    }

    fn record_bounty_disbursement(env: &Env, escrow_id: u32, amount: i128) {
        if amount <= 0 {
            return;
        }

        if let Some(mut bounty_data) = env
            .storage()
            .persistent()
            .get::<DataKey2, BountyData>(&DataKey2::BountyData(escrow_id))
        {
            bounty_data.fees_disbursed += amount;
            env.storage()
                .persistent()
                .set(&DataKey2::BountyData(escrow_id), &bounty_data);
            env.storage().persistent().extend_ttl(
                &DataKey2::BountyData(escrow_id),
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );
        }
    }

    fn is_open_escrow_status(status: EscrowStatus) -> bool {
        matches!(
            status,
            EscrowStatus::Active | EscrowStatus::PartiallyReleased | EscrowStatus::InspectionPassed
        )
    }

    fn is_terminal_escrow_status(status: EscrowStatus) -> bool {
        matches!(
            status,
            EscrowStatus::Released
                | EscrowStatus::Resolved
                | EscrowStatus::Refunded
                | EscrowStatus::Abandoned
        )
    }

    fn next_escrow_id(env: &Env) -> u32 {
        let mut counter: u32 = env
            .storage()
            .instance()
            .get(&DataKey::EscrowCounter)
            .unwrap_or(0);
        let id = counter;
        counter += 1;
        env.storage()
            .instance()
            .set(&DataKey::EscrowCounter, &counter);
        id
    }

    fn next_multi_asset_escrow_id(env: &Env) -> u32 {
        let mut counter: u32 = env
            .storage()
            .instance()
            .get(&DataKey3::MultiAssetEscrowCounter)
            .unwrap_or(0);
        let id = counter;
        counter += 1;
        env.storage()
            .instance()
            .set(&DataKey3::MultiAssetEscrowCounter, &counter);
        id
    }

    /// Transfer every asset in a multi-asset escrow from the contract to its
    /// seller(s), splitting each asset by seller bps share. The first seller
    /// absorbs integer-division dust, matching `transfer_to_sellers`.
    fn transfer_multi_asset_to_sellers(env: &Env, escrow: &MultiAssetEscrow) {
        for i in 0..escrow.assets.len() {
            let asset = escrow.assets.get(i).unwrap();
            Self::transfer_amount_to_sellers(env, &asset.token, asset.amount, &escrow.sellers);
        }
    }

    /// Split `amount` of `token` from the contract across `sellers` by bps share.
    /// The first seller absorbs integer-division dust.
    fn transfer_amount_to_sellers(
        env: &Env,
        token: &Address,
        amount: i128,
        sellers: &Vec<(Address, u32)>,
    ) {
        if amount <= 0 {
            return;
        }
        let client = token::Client::new(env, token);

        if sellers.len() <= 1 {
            let recipient = sellers.get(0).unwrap().0;
            client.transfer(&env.current_contract_address(), &recipient, &amount);
            return;
        }

        let mut distributed: i128 = 0;
        for j in 1..sellers.len() {
            let (addr, bps) = sellers.get(j).unwrap();
            let share = (amount * bps as i128) / 10_000;
            if share > 0 {
                client.transfer(&env.current_contract_address(), &addr, &share);
            }
            distributed += share;
        }

        let (first_seller, _) = sellers.get(0).unwrap();
        let first_share = amount - distributed;
        if first_share > 0 {
            client.transfer(&env.current_contract_address(), &first_seller, &first_share);
        }
    }

    fn is_open_multi_asset_status(status: EscrowStatus) -> bool {
        matches!(status, EscrowStatus::Active | EscrowStatus::PartiallyReleased)
    }

    fn next_receipt_id(env: &Env) -> u32 {
        let mut counter: u32 = env
            .storage()
            .instance()
            .get(&DataKey::EscrowReceiptCounter)
            .unwrap_or(0);
        let id = counter;
        counter += 1;
        env.storage()
            .instance()
            .set(&DataKey::EscrowReceiptCounter, &counter);
        id
    }

    fn get_receipt_holder(env: &Env, escrow_id: u32) -> Option<Address> {
        if let Some(receipt_id) = env.storage().persistent().get::<_, u32>(&DataKey::EscrowReceiptByEscrow(escrow_id)) {
            if let Some(receipt) = env.storage().persistent().get::<_, EscrowReceipt>(&DataKey::EscrowReceipt(receipt_id)) {
                return Some(receipt.holder);
            }
        }
        None
    }

    fn burn_receipt_if_exists(env: &Env, escrow_id: u32) {
        if let Some(receipt_id) = env.storage().persistent().get::<_, u32>(&DataKey::EscrowReceiptByEscrow(escrow_id)) {
            if let Some(receipt) = env.storage().persistent().get::<_, EscrowReceipt>(&DataKey::EscrowReceipt(receipt_id)) {
                env.storage().persistent().remove(&DataKey::EscrowReceipt(receipt_id));
                env.storage().persistent().remove(&DataKey::EscrowReceiptByEscrow(escrow_id));
                events::emit_escrow_receipt_burned(env, receipt.receipt_id, escrow_id);
            }
        }
    }

    fn try_auto_renew(env: &Env, old_escrow_id: u32, source: &Escrow) {
        // ── New AutoRenewConfig path ──────────────────────────────────────────
        if let Some(max_renewals) = source.extensions.auto_renew_max_renewals {
            // Check if buyer has cancelled renewals for this escrow chain
            let cancelled: bool = env
                .storage()
                .persistent()
                .get(&DataKey2::AutoRenewalCancelled(old_escrow_id))
                .unwrap_or(false);
            if cancelled {
                return;
            }

            let renewals_completed = source.extensions.renewals_completed;

            // Enforce max_renewals cap
            if renewals_completed >= max_renewals {
                return;
            }

            let renewal_index = renewals_completed + 1;

            // Attempt to pull funds from buyer's pre-approved allowance
            let token_client = token::Client::new(env, &source.token);
            let transfer_result = token_client.try_transfer_from(
                &env.current_contract_address(),
                &source.buyer,
                &env.current_contract_address(),
                &source.amount,
            );

            if transfer_result.is_err() {
                // Insufficient allowance — emit RenewalFailed and return gracefully
                events::emit_renewal_failed(
                    env,
                    old_escrow_id,
                    renewal_index,
                    soroban_sdk::String::from_str(env, "InsufficientAllowance"),
                );
                return;
            }

            // Compute new deadline using renewal_interval_ledgers converted to seconds
            // (Soroban ledger ≈ 5 s; we store interval in ledgers but deadline is unix timestamp)
            let interval_secs = (source.extensions.auto_renew_interval_ledgers.unwrap_or(0) as u64) * 5;
            let now = env.ledger().timestamp();
            let new_deadline = now + interval_secs;

            let new_escrow_id = Self::next_escrow_id(env);

            Self::record_status_history(env, new_escrow_id, EscrowStatus::Active);
            let renewed = Escrow {
                id: new_escrow_id,
                buyer: source.buyer.clone(),
                seller: source.seller.clone(),
                arbiter: source.arbiter.clone(),
                amount: source.amount,
                original_amount: source.original_amount,
                token: source.token.clone(),
                status: EscrowStatus::Active,
                created_at: now,
                deadline: new_deadline,
                metadata_hash: source.metadata_hash.clone(),
                sellers: source.sellers.clone(),
                extensions: EscrowExtensions {
                    auto_renew: source.extensions.auto_renew,
                    renewal_count: source.extensions.renewal_count,
                    renewals_remaining: source.extensions.renewals_remaining.saturating_sub(1),
                    dispute_timeout_seconds: source.extensions.dispute_timeout_seconds,
                    buyer_inactivity_secs: source.extensions.buyer_inactivity_secs,
                    min_lock_until: source.extensions.min_lock_until,
                    release_base: source.extensions.release_base.clone(),
                    release_quote: source.extensions.release_quote.clone(),
                    release_comparison: source.extensions.release_comparison,
                    release_threshold_price: source.extensions.release_threshold_price,
                    arbiter_fee_bps: source.extensions.arbiter_fee_bps,
                    dispute_default_winner: source.extensions.dispute_default_winner,
                    required_collateral_bps: source.extensions.required_collateral_bps,
                    collateral_forfeit_bps: source.extensions.collateral_forfeit_bps,
                    collateral_deposit_deadline: 0,
                    collateral_amount: 0,
                    delivery_proof_hash: source.extensions.delivery_proof_hash.clone(),
                    inspector: source.extensions.inspector.clone(),
                    auto_renew_max_renewals: Some(max_renewals),
                    auto_renew_interval_ledgers: source.extensions.auto_renew_interval_ledgers,
                    renewals_completed: renewal_index,
                },
                top_up_history: Vec::new(env),
                top_up_acknowledged: false,
            };

            env.storage()
                .persistent()
                .set(&DataKey::Escrow(new_escrow_id), &renewed);
            env.storage().persistent().extend_ttl(
                &DataKey::Escrow(new_escrow_id),
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );

            // #150: Initialize LastBuyerAction for renewed escrow
            if source.extensions.buyer_inactivity_secs > 0 {
                env.storage()
                    .persistent()
                    .set(&DataKey::LastBuyerAction(new_escrow_id), &now);
                env.storage().persistent().extend_ttl(
                    &DataKey::LastBuyerAction(new_escrow_id),
                    PERSISTENT_LIFETIME_THRESHOLD,
                    PERSISTENT_BUMP_AMOUNT,
                );
            }

            // Append new_escrow_id to the renewal history of the ORIGINAL escrow.
            // old_escrow_id may itself be a renewed successor several hops into the
            // chain, so resolve the true original via RenewalOriginalId before
            // appending, and propagate that original id forward to new_escrow_id.
            let original_id: u32 = env
                .storage()
                .persistent()
                .get(&DataKey2::RenewalOriginalId(old_escrow_id))
                .unwrap_or(old_escrow_id);

            env.storage()
                .persistent()
                .set(&DataKey2::RenewalOriginalId(new_escrow_id), &original_id);
            env.storage().persistent().extend_ttl(
                &DataKey2::RenewalOriginalId(new_escrow_id),
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );

            let history_key = DataKey2::RenewalHistory(original_id);
            let mut history: Vec<u32> = env
                .storage()
                .persistent()
                .get(&history_key)
                .unwrap_or(Vec::new(env));
            history.push_back(new_escrow_id);
            env.storage().persistent().set(&history_key, &history);
            env.storage().persistent().extend_ttl(
                &history_key,
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );

            events::emit_escrow_auto_renewed_v2(env, old_escrow_id, new_escrow_id, renewal_index);
            return;
        }

        // ── Legacy auto_renew path (backward-compatible) ─────────────────────
        if !source.extensions.auto_renew {
            return;
        }

        if source.extensions.renewal_count != 0 && source.extensions.renewals_remaining == 0 {
            return;
        }

        let allowance: u32 = env
            .storage()
            .persistent()
            .get(&DataKey::RenewalAllowance(old_escrow_id))
            .unwrap_or(0);
        if allowance == 0 {
            panic_with_error!(&env, EscrowErrorExt4::InsufficientRenewalAllowance);
        }

        let duration = source.deadline.saturating_sub(source.created_at);
        if duration == 0 {
            panic_with_error!(&env, EscrowErrorExt4::EscrowRenewalDurationMustBePositive);
        }

        let client = token::Client::new(env, &source.token);
        client.transfer_from(
            &env.current_contract_address(),
            &source.buyer,
            &env.current_contract_address(),
            &source.amount,
        );

        let new_escrow_id = Self::next_escrow_id(env);
        let now = env.ledger().timestamp();
        let renewals_remaining = if source.extensions.renewal_count == 0 {
            0
        } else {
            source.extensions.renewals_remaining - 1
        };

        Self::record_status_history(env, new_escrow_id, EscrowStatus::Active);
        let renewed = Escrow {
            id: new_escrow_id,
            buyer: source.buyer.clone(),
            seller: source.seller.clone(),
            arbiter: source.arbiter.clone(),
            amount: source.amount,
            original_amount: source.original_amount,
            token: source.token.clone(),
            status: EscrowStatus::Active,
            created_at: now,
            deadline: now + duration,
            metadata_hash: source.metadata_hash.clone(),
            sellers: source.sellers.clone(),
            extensions: EscrowExtensions {
                auto_renew: source.extensions.auto_renew,
                renewal_count: source.extensions.renewal_count,
                renewals_remaining,
                dispute_timeout_seconds: source.extensions.dispute_timeout_seconds,
                buyer_inactivity_secs: source.extensions.buyer_inactivity_secs,
                min_lock_until: source.extensions.min_lock_until,
                release_base: source.extensions.release_base.clone(),
                release_quote: source.extensions.release_quote.clone(),
                release_comparison: source.extensions.release_comparison,
                release_threshold_price: source.extensions.release_threshold_price,
                arbiter_fee_bps: source.extensions.arbiter_fee_bps,
                dispute_default_winner: source.extensions.dispute_default_winner,
                required_collateral_bps: source.extensions.required_collateral_bps,
                collateral_forfeit_bps: source.extensions.collateral_forfeit_bps,
                collateral_deposit_deadline: 0,
                collateral_amount: 0,
                delivery_proof_hash: source.extensions.delivery_proof_hash.clone(),
                inspector: source.extensions.inspector.clone(),
                auto_renew_max_renewals: None,

                auto_renew_interval_ledgers: None,
                renewals_completed: 0,
            },
            top_up_history: Vec::new(&env),
            top_up_acknowledged: false,
        };

        // #150: Initialize LastBuyerAction for renewed escrow
        if source.extensions.buyer_inactivity_secs > 0 {
            env.storage()
                .persistent()
                .set(&DataKey::LastBuyerAction(new_escrow_id), &now);
            env.storage().persistent().extend_ttl(
                &DataKey::LastBuyerAction(new_escrow_id),
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );
        }

        env.storage()
            .persistent()
            .set(&DataKey::Escrow(new_escrow_id), &renewed);
        env.storage().persistent().extend_ttl(
            &DataKey::Escrow(new_escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        let remaining_allowance = allowance - 1;
        env.storage()
            .persistent()
            .set(&DataKey::RenewalAllowance(new_escrow_id), &remaining_allowance);
        env.storage().persistent().extend_ttl(
            &DataKey::RenewalAllowance(new_escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_escrow_auto_renewed(env, old_escrow_id, new_escrow_id, renewals_remaining);
    }

    /// Seconds of the escrow's force-majeure hold elapsed as of now, capped at the
    /// hold's `max_end`. Zero when the escrow is not on hold.
    fn force_majeure_held_seconds(env: &Env, escrow_id: u32) -> u64 {
        match env
            .storage()
            .persistent()
            .get::<_, ForceMajeureHold>(&DataKey3::ForceMajeureHold(escrow_id))
        {
            Some(hold) => env
                .ledger()
                .timestamp()
                .min(hold.max_end)
                .saturating_sub(hold.started_at),
            None => 0,
        }
    }

    /// The escrow's deadline clock: wall-clock time minus any force-majeure hold time.
    /// Auto-release, inactivity and dispute timeouts are evaluated against this clock,
    /// so they do not advance while the escrow is on hold.
    fn escrow_clock(env: &Env, escrow_id: u32) -> u64 {
        env.ledger()
            .timestamp()
            .saturating_sub(Self::force_majeure_held_seconds(env, escrow_id))
    }

    fn require_not_on_force_majeure_hold(env: &Env, escrow_id: u32) {
        if env
            .storage()
            .persistent()
            .has(&DataKey3::ForceMajeureHold(escrow_id))
        {
            panic_with_error!(env, EscrowErrorExt8::CannotChangeDeadlineWhileOnForceMajeureHold);
        }
    }

    /// Extend every deadline frozen by a hold by `held` seconds. Covers the escrow
    /// deadline, the inactivity clock, the dispute clock and pending deadline proposals.
    fn shift_deadlines_after_hold(env: &Env, escrow_id: u32, escrow: &mut Escrow, held: u64) {
        if held == 0 {
            return;
        }

        escrow.deadline = escrow.deadline.saturating_add(held);

        let last_action_key = DataKey::LastBuyerAction(escrow_id);
        if let Some(last_action) = env.storage().persistent().get::<_, u64>(&last_action_key) {
            env.storage()
                .persistent()
                .set(&last_action_key, &last_action.saturating_add(held));
        }

        let dispute_start_key = DataKey::DisputeDeadlineStart(escrow_id);
        if let Some(start) = env.storage().persistent().get::<_, u64>(&dispute_start_key) {
            env.storage()
                .persistent()
                .set(&dispute_start_key, &start.saturating_add(held));
        }

        let dispute_key = DataKey::Dispute(escrow_id);
        if let Some(mut dispute) = env.storage().persistent().get::<_, Dispute>(&dispute_key) {
            dispute.created_at = dispute.created_at.saturating_add(held);
            env.storage().persistent().set(&dispute_key, &dispute);
        }

        let deadline_proposal_key = DataKey::DeadlineProposal(escrow_id);
        if let Some(mut proposal) = env
            .storage()
            .persistent()
            .get::<_, DeadlineProposal>(&deadline_proposal_key)
        {
            proposal.new_deadline = proposal.new_deadline.saturating_add(held);
            env.storage()
                .persistent()
                .set(&deadline_proposal_key, &proposal);
        }

        let amendment_key = DataKey2::AmendmentProposal(escrow_id);
        if let Some(mut proposal) = env
            .storage()
            .persistent()
            .get::<_, AmendmentProposal>(&amendment_key)
        {
            if let Some(new_deadline) = proposal.new_deadline {
                proposal.new_deadline = Some(new_deadline.saturating_add(held));
                env.storage().persistent().set(&amendment_key, &proposal);
            }
        }
    }

    /// Update the LastBuyerAction timestamp for inactivity tracking (#150).
    /// Only records when inactivity release is enabled for the escrow.
    fn update_last_buyer_action(env: &Env, escrow: &Escrow) {
        if escrow.extensions.buyer_inactivity_secs == 0 {
            return;
        }
        let now = Self::escrow_clock(env, escrow.id);
        env.storage()
            .persistent()
            .set(&DataKey::LastBuyerAction(escrow.id), &now);
        env.storage().persistent().extend_ttl(
            &DataKey::LastBuyerAction(escrow.id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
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

    // ─── #225: Escrow Buyer Deposit Top-Up ───────────────────────────────────

    /// Admin sets the maximum cumulative top-up as basis points of the original amount.
    /// Default: 5000 bps = 50%.
    pub fn set_max_top_up_bps(env: Env, admin: Address, max_top_up_bps: u32) {
        Self::require_not_paused(&env);
        admin.require_auth();
        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Not initialized");
        if admin != stored_admin {
            panic_with_error!(&env, EscrowErrorExt4::OnlyAdminCanSetMaxTopUpBps);
        }
        env.storage().instance().set(&DataKey::MaxTopUpBps, &max_top_up_bps);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Returns the configured maximum top-up as basis points of the original amount.
    /// Default: 5000 bps (50%) if never set.
    pub fn get_max_top_up_bps(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::MaxTopUpBps)
            .unwrap_or(5_000)
    }

    /// #1255: Admin sets the maximum number of open disputes a single buyer may hold.
    /// 0 disables the cap (unlimited).
    pub fn set_max_open_disputes_per_buyer(env: Env, admin: Address, max_open_disputes: u32) {
        Self::require_not_paused(&env);
        admin.require_auth();
        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Not initialized");
        if admin != stored_admin {
            panic_with_error!(&env, EscrowErrorExt5::OnlyAdminCanSetMaxOpenDisputesPerBuyer);
        }
        env.storage()
            .instance()
            .set(&DataKey3::MaxOpenDisputesPerBuyer, &max_open_disputes);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// #1255: Returns the max open disputes per buyer (0 = unlimited, default).
    pub fn get_max_open_disputes_per_buyer(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey3::MaxOpenDisputesPerBuyer)
            .unwrap_or(0)
    }

    /// #1255: Returns the number of open (dispute-state) escrows held by a buyer.
    pub fn get_buyer_open_dispute_count(env: Env, buyer: Address) -> u32 {
        Self::buyer_open_dispute_count(&env, &buyer)
    }


    // ─── #219: Multi-Party Split Release ─────────────────────────────────────

    /// Create an escrow with explicit multi-party seller splits.
    /// `sellers` is a list of (address, bps) where bps must sum to 10,000.
    /// On release, each seller receives their proportional share of the net amount.
    /// Emits `MultiSellerEscrowCreated` in addition to the standard escrow events.
    pub fn create_multi_seller_escrow(
        env: Env,
        buyer: Address,
        sellers: Vec<(Address, u32)>,
        arbiter: Address,
        amount: i128,
        token: Address,
        deadline: u64,
        metadata_hash: Option<BytesN<32>>,
        required_collateral_bps: u32,
        collateral_forfeit_bps: u32,
        collateral_deposit_window: u64,
    ) -> u32 {
        Self::require_not_paused(&env);
        buyer.require_auth();
        if collateral_forfeit_bps > 10_000 {
            panic_with_error!(&env, EscrowErrorExt4::CollateralForfeitBpsCannotExceed10000);
        }
        if sellers.is_empty() {
            panic_with_error!(&env, EscrowErrorExt4::AtLeastOneSellerRequired);
        }
        let primary_seller = sellers.get(0).unwrap().0;
        let escrow_id = Self::create_escrow_core(
            &env,
            &buyer,
            EscrowCreateRequest {
                seller: primary_seller,
                arbiter,
                amount,
                token,
                deadline,
                metadata_hash,
                sellers,
                auto_renew: false,
                renewal_count: 0,
                buyer_inactivity_secs: 0,
                min_lock_until: None,
                release_base: None,
                release_quote: None,
                release_comparison: None,
                release_threshold_price: None,
                arbiter_fee_bps: None,
                dispute_default_winner: None,
                auto_renew_max_renewals: None,

                auto_renew_interval_ledgers: None,
            },
        );
        if required_collateral_bps > 0 {
            let mut escrow: Escrow = env
                .storage()
                .persistent()
                .get(&DataKey::Escrow(escrow_id))
                .expect("Escrow not found");
            let collateral_amount = (amount as u128 * required_collateral_bps as u128 / 10_000) as i128;
            let deposit_deadline = env.ledger().timestamp() + collateral_deposit_window;
            escrow.status = EscrowStatus::AwaitingCollateral;
            Self::record_status_history(&env, escrow_id, EscrowStatus::AwaitingCollateral);
            escrow.extensions.required_collateral_bps = required_collateral_bps;
            escrow.extensions.collateral_forfeit_bps = collateral_forfeit_bps;
            escrow.extensions.collateral_deposit_deadline = deposit_deadline;
            escrow.extensions.collateral_amount = collateral_amount;
            Self::save_escrow(&env, escrow_id, &escrow);
        }
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        escrow_id
    }

    /// Seller deposits the required collateral; escrow transitions from AwaitingCollateral to Active.
    pub fn deposit_collateral(env: Env, seller: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        seller.require_auth();
        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");
        if escrow.seller != seller {
            panic_with_error!(&env, EscrowErrorExt4::OnlySellerCanDepositCollateral);
        }
        if escrow.status != EscrowStatus::AwaitingCollateral {
            panic_with_error!(&env, EscrowErrorExt4::EscrowIsNotAwaitingCollateral);
        }
        let now = env.ledger().timestamp();
        if now > escrow.extensions.collateral_deposit_deadline {
            panic_with_error!(&env, EscrowErrorExt4::CollateralDepositWindowHasExpired);
        }
        let collateral = escrow.extensions.collateral_amount;
        let client = token::Client::new(&env, &escrow.token);
        client.transfer(&seller, &env.current_contract_address(), &collateral);
        env.storage()
            .persistent()
            .set(&DataKey::SellerCollateral(escrow_id), &collateral);
        env.storage().persistent().extend_ttl(
            &DataKey::SellerCollateral(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        escrow.status = EscrowStatus::Active;
        Self::record_status_history(&env, escrow_id, EscrowStatus::Active);
        Self::save_escrow(&env, escrow_id, &escrow);
        events::emit_collateral_deposited(&env, escrow_id, seller, collateral);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    // ─── #146: Post-Resolution Rating System ─────────────────────────────────

    /// Submit a 1-5 star rating for the counterparty after escrow completion.
    /// Callable by buyer (rating seller) or seller (rating buyer).
    /// Only allowed once per escrow per rater; escrow must be Released or Resolved.
    pub fn submit_rating(
        env: Env,
        rater: Address,
        escrow_id: u32,
        rating: u32,
        comment_hash: Option<BytesN<32>>,
    ) {
        rater.require_auth();
        if rating < 1 || rating > 5 {
            panic_with_error!(&env, EscrowErrorExt4::RatingMustBeBetween1And5);
        }
        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");
        if escrow.status != EscrowStatus::Released && escrow.status != EscrowStatus::Resolved {
            panic_with_error!(&env, EscrowErrorExt4::RatingOnlyAllowedAfterEscrowIsReleasedOrResolved);
        }
        let ratee = if rater == escrow.buyer {
            escrow.seller.clone()
        } else if rater == escrow.seller {
            escrow.buyer.clone()
        } else {
            panic_with_error!(&env, EscrowErrorExt4::OnlyBuyerOrSellerCanSubmitRating);
        };
        let rating_key = DataKey2::RatingSubmitted(escrow_id, rater.clone());
        if env.storage().persistent().has(&rating_key) {
            panic_with_error!(&env, EscrowErrorExt4::RatingAlreadySubmittedEscrow);
        }
        env.storage().persistent().set(&rating_key, &true);
        env.storage().persistent().extend_ttl(
            &rating_key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        let score_key = DataKey2::RatingScore(ratee.clone());
        let (total_score, count): (u64, u32) = env
            .storage()
            .persistent()
            .get(&score_key)
            .unwrap_or((0u64, 0u32));
        let new_total = total_score + rating as u64;
        let new_count = count + 1;
        env.storage()
            .persistent()
            .set(&score_key, &(new_total, new_count));
        env.storage().persistent().extend_ttl(
            &score_key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        events::emit_rating_submitted(&env, escrow_id, rater, ratee, rating, comment_hash);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Seller submits a raw proof. If sha256(proof) matches the stored delivery_proof_hash,
    /// the escrow is automatically released to the seller.
    pub fn submit_delivery_proof(env: Env, seller: Address, escrow_id: u32, proof: BytesN<32>) {
        Self::require_not_paused(&env);
        seller.require_auth();
        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");
        if escrow.seller != seller {
            panic_with_error!(&env, EscrowErrorExt4::OnlySellerCanSubmitDeliveryProof);
        }
        if escrow.status == EscrowStatus::Disputed {
            panic_with_error!(&env, EscrowErrorExt4::ProofSubmissionLockedEscrowIsUnderDispute);
        }
        if !Self::is_open_escrow_status(escrow.status) {
            panic_with_error!(&env, EscrowError::EscrowIsNotActive);
        }
        let expected_hash = escrow
            .extensions
            .delivery_proof_hash
            .clone()
            .expect("No delivery proof hash set on this escrow");
        let proof_bytes = soroban_sdk::Bytes::from(proof.clone());
        let computed: BytesN<32> = env.crypto().sha256(&proof_bytes).into();
        if computed != expected_hash {
            panic_with_error!(&env, EscrowErrorExt4::InvalidDeliveryProof);
        }
        let total = escrow.amount;
        Self::transfer_to_sellers(&env, &escrow, total, escrow_id);
        escrow.status = EscrowStatus::Released;
        Self::record_status_history(&env, escrow_id, EscrowStatus::Released);
        Self::save_escrow(&env, escrow_id, &escrow);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        events::emit_delivery_proof_submitted(&env, escrow_id, seller, computed, true);
    }

    /// #420: Seller raises a veto to block an imminent fund release.
    /// A veto is only permitted if the cooldown window since the last veto has elapsed.
    /// Emits `SellerVetoRaised`.
    pub fn raise_seller_veto(env: Env, seller: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        seller.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if escrow.seller != seller {
            panic_with_error!(&env, EscrowErrorExt4::OnlyEscrowSellerCanRaiseVeto);
        }
        if !Self::is_open_escrow_status(escrow.status) {
            panic_with_error!(&env, EscrowError::EscrowIsNotActive);
        }

        // Enforce cooldown: reject if a prior veto was raised within the window.
        let cooldown: u64 = env
            .storage()
            .instance()
            .get(&DataKey2::VetoCooldownSeconds)
            .unwrap_or(DEFAULT_VETO_COOLDOWN_SECONDS);

        if let Some(last_ts) = env
            .storage()
            .persistent()
            .get::<DataKey2, u64>(&DataKey2::SellerVetoLastTimestamp(escrow_id))
        {
            if env.ledger().timestamp() < last_ts + cooldown {
                panic_with_error!(&env, EscrowErrorExt4::VetoCooldownActive);
            }
        }

        let now = env.ledger().timestamp();
        env.storage()
            .persistent()
            .set(&DataKey2::SellerVetoLastTimestamp(escrow_id), &now);
        env.storage().persistent().extend_ttl(
            &DataKey2::SellerVetoLastTimestamp(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_seller_veto_raised(&env, escrow_id, seller, now);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// #420: Admin overrides an active seller veto, allowing fund release to proceed.
    /// Resets the cooldown timer so the seller cannot immediately re-veto.
    /// Emits `VetoOverridden`.
    pub fn admin_override_veto(env: Env, admin: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        Self::require_admin(&env, &admin);

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");
        if !Self::is_open_escrow_status(escrow.status) {
            panic_with_error!(&env, EscrowError::EscrowIsNotActive);
        }

        // Overriding resets the timestamp to now, starting a fresh cooldown window.
        // This prevents the seller from immediately raising a new veto after the override.
        let now = env.ledger().timestamp();
        env.storage()
            .persistent()
            .set(&DataKey2::SellerVetoLastTimestamp(escrow_id), &now);
        env.storage().persistent().extend_ttl(
            &DataKey2::SellerVetoLastTimestamp(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_veto_overridden(&env, escrow_id, admin.clone(), now);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// #420: Admin sets the global veto cooldown window in seconds (default 7 days).
    /// Setting to 0 effectively disables the cooldown (not recommended).
    pub fn set_veto_cooldown_seconds(env: Env, admin: Address, seconds: u64) {
        Self::require_admin(&env, &admin);
        env.storage()
            .instance()
            .set(&DataKey2::VetoCooldownSeconds, &seconds);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// #420: Returns the current veto cooldown window in seconds.
    pub fn get_veto_cooldown_seconds(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&DataKey2::VetoCooldownSeconds)
            .unwrap_or(DEFAULT_VETO_COOLDOWN_SECONDS)
    }

    /// #319: Returns the max bounty rejection rounds (default 3).
    pub fn get_max_bounty_rejection_rounds(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey2::MaxBountyRejectionRounds)
            .unwrap_or(DEFAULT_MAX_BOUNTY_REJECTION_ROUNDS)
    }

    /// #229: Returns the cancellation response window in seconds (default 1 day = 86400).
    pub fn get_cancellation_response_window(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&DataKey::CancellationResponseWindow)
            .unwrap_or(DEFAULT_CANCELLATION_RESPONSE_WINDOW)
    }

    /// #244: Returns the seller transfer veto window in ledgers (default 200).
    pub fn get_seller_transfer_veto_window(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey2::SellerTransferVetoWindow)
            .unwrap_or(DEFAULT_SELLER_TRANSFER_VETO_WINDOW)
    }

    /// Returns the pending seller transfer proposal for an escrow, if any.
    /// None once the proposal has been resolved (approved, vetoed, or expired-approved)
    /// or if no transfer was ever proposed.
    pub fn get_seller_transfer_proposal(env: Env, escrow_id: u32) -> Option<SellerTransferProposal> {
        env.storage()
            .persistent()
            .get(&DataKey2::SellerTransferProposal(escrow_id))
    }

    /// Buyer explicitly approves the seller transfer, finalising it immediately.
    pub fn approve_seller_transfer(env: Env, buyer: Address, escrow_id: u32) {
        buyer.require_auth();
        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");
        if escrow.buyer != buyer {
            panic_with_error!(&env, EscrowErrorExt4::OnlyBuyerCanApprove);
        }
        if escrow.status != EscrowStatus::AwaitingBuyerVetoDecision {
            panic_with_error!(&env, EscrowErrorExt4::NoPendingSellerTransfer);
        }
        let proposal: SellerTransferProposal = env
            .storage()
            .persistent()
            .get(&DataKey2::SellerTransferProposal(escrow_id))
            .expect("Proposal not found");
        escrow.seller = proposal.new_seller.clone();
        let old_status = escrow.status;
        escrow.status = EscrowStatus::Active;

        // #578: Update active dispute count
        Self::update_dispute_count(&env, &escrow.buyer, old_status, EscrowStatus::Active);

        Self::record_status_history(&env, escrow_id, EscrowStatus::Active);
        Self::save_escrow(&env, escrow_id, &escrow);
        env.storage()
            .persistent()
            .remove(&DataKey2::SellerTransferProposal(escrow_id));
        events::emit_seller_transfer_approved(&env, escrow_id, proposal.new_seller);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    // ── #366: Seller Veto Override Mechanism ─────────────────────────────────

    /// Admin sets the veto override window in seconds (how long must elapse before admin can override).
    pub fn set_veto_override_window(env: Env, admin: Address, window_seconds: u64) {
        Self::require_not_paused(&env);
        admin.require_auth();
        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Not initialized");
        if admin != stored_admin {
            panic_with_error!(&env, EscrowErrorExt4::OnlyAdminCanSetVetoOverrideWindow);
        }
        if window_seconds == 0 {
            panic_with_error!(&env, EscrowErrorExt4::WindowSecondsMustBePositive);
        }
        env.storage()
            .persistent()
            .set(&DataKey2::VetoOverrideWindow, &window_seconds);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// #882: Returns the currently configured veto override window in seconds.
    /// Defaults to `DEFAULT_VETO_OVERRIDE_WINDOW_SECONDS` (48 hours) if never set.
    pub fn get_veto_override_window(env: Env) -> u64 {
        env.storage()
            .persistent()
            .get(&DataKey2::VetoOverrideWindow)
            .unwrap_or(DEFAULT_VETO_OVERRIDE_WINDOW_SECONDS)
    }

    /// Seller cancels their veto before the override window elapses, restoring normal flow.
    pub fn cancel_seller_veto(env: Env, seller: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        seller.require_auth();
        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");
        if escrow.seller != seller {
            panic_with_error!(&env, EscrowErrorExt4::OnlyEscrowSellerCanCancelVeto);
        }
        let veto_ts: u64 = env
            .storage()
            .persistent()
            .get(&DataKey2::VetoTimestamp(escrow_id))
            .expect("No active veto to cancel");
        let window: u64 = env
            .storage()
            .persistent()
            .get(&DataKey2::VetoOverrideWindow)
            .unwrap_or(DEFAULT_VETO_OVERRIDE_WINDOW_SECONDS);
        let now = env.ledger().timestamp();
        if now > veto_ts.saturating_add(window) {
            panic_with_error!(&env, EscrowErrorExt4::VetoWindowElapsed);
        }
        env.storage()
            .persistent()
            .remove(&DataKey2::VetoTimestamp(escrow_id));
        events::emit_seller_veto_cancelled(&env, escrow_id, seller);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Admin overrides a seller veto after the override window has elapsed.
    /// Requires no active dispute. Releases funds to buyer and records the reason hash immutably.
    pub fn override_veto(env: Env, admin: Address, escrow_id: u32, reason_hash: BytesN<32>) {
        Self::require_not_paused(&env);
        admin.require_auth();
        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Not initialized");
        if admin != stored_admin {
            panic_with_error!(&env, EscrowErrorExt4::OnlyAdminCanOverrideSellerVeto);
        }
        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");
        // Block if an active dispute exists
        if escrow.status == EscrowStatus::Disputed || escrow.status == EscrowStatus::PartiallyDisputed {
            panic_with_error!(&env, EscrowErrorExt4::ActiveDisputeExists);
        }
        let veto_ts: u64 = env
            .storage()
            .persistent()
            .get(&DataKey2::VetoTimestamp(escrow_id))
            .expect("No active veto to override");
        let window: u64 = env
            .storage()
            .persistent()
            .get(&DataKey2::VetoOverrideWindow)
            .unwrap_or(DEFAULT_VETO_OVERRIDE_WINDOW_SECONDS);
        let now = env.ledger().timestamp();
        if now <= veto_ts.saturating_add(window) {
            panic_with_error!(&env, EscrowErrorExt4::VetoWindowNotElapsed);
        }
        let elapsed = now.saturating_sub(veto_ts);
        // Store reason hash immutably
        env.storage()
            .persistent()
            .set(&DataKey2::VetoReasonHash(escrow_id), &reason_hash);
        env.storage().persistent().extend_ttl(
            &DataKey2::VetoReasonHash(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        // Remove the veto
        env.storage()
            .persistent()
            .remove(&DataKey2::VetoTimestamp(escrow_id));
        // Release funds to buyer
        let amount = escrow.amount;
        Self::transfer_to_buyers(&env, &escrow, amount, escrow_id);
        escrow.status = EscrowStatus::Refunded;
        Self::record_status_history(&env, escrow_id, EscrowStatus::Refunded);
        Self::save_escrow(&env, escrow_id, &escrow);
        events::emit_veto_overridden(&env, escrow_id, admin, elapsed);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Anyone can call this after the veto window expires to finalise the transfer.
    pub fn expire_seller_transfer_veto(env: Env, escrow_id: u32) {
        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");
        if escrow.status != EscrowStatus::AwaitingBuyerVetoDecision {
            panic_with_error!(&env, EscrowErrorExt4::NoPendingSellerTransfer);
        }
        let proposal: SellerTransferProposal = env
            .storage()
            .persistent()
            .get(&DataKey2::SellerTransferProposal(escrow_id))
            .expect("Proposal not found");
        if env.ledger().sequence() <= proposal.veto_deadline {
            panic_with_error!(&env, EscrowErrorExt4::VetoWindowHasNotExpiredYet);
        }
        escrow.seller = proposal.new_seller.clone();
        let old_status = escrow.status;
        escrow.status = EscrowStatus::Active;

        // #578: Update active dispute count
        Self::update_dispute_count(&env, &escrow.buyer, old_status, EscrowStatus::Active);

        Self::record_status_history(&env, escrow_id, EscrowStatus::Active);
        Self::save_escrow(&env, escrow_id, &escrow);
        env.storage()
            .persistent()
            .remove(&DataKey2::SellerTransferProposal(escrow_id));
        events::emit_seller_transfer_expired_approved(&env, escrow_id, proposal.new_seller);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Seller initiates a role transfer to a new address.
    /// Sets escrow status to AwaitingBuyerVetoDecision.
    pub fn transfer_seller_role(env: Env, seller: Address, escrow_id: u32, new_seller: Address) {
        Self::require_not_paused(&env);
        seller.require_auth();
        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");
        if escrow.seller != seller {
            panic_with_error!(&env, EscrowErrorExt4::OnlyCurrentSellerCanInitiateTransfer);
        }
        if escrow.status != EscrowStatus::Active {
            panic_with_error!(&env, EscrowErrorExt4::EscrowMustBeActiveToTransferSellerRole);
        }
        let veto_window: u32 = env
            .storage()
            .instance()
            .get(&DataKey2::SellerTransferVetoWindow)
            .unwrap_or(200);
        let veto_deadline = env.ledger().sequence() + veto_window;
        let proposal = SellerTransferProposal {
            original_seller: seller.clone(),
            new_seller: new_seller.clone(),
            veto_deadline,
        };
        env.storage()
            .persistent()
            .set(&DataKey2::SellerTransferProposal(escrow_id), &proposal);
        env.storage().persistent().extend_ttl(
            &DataKey2::SellerTransferProposal(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        let old_status = escrow.status;
        escrow.status = EscrowStatus::AwaitingBuyerVetoDecision;
        
        // #578: Update active dispute count
        Self::update_dispute_count(&env, &escrow.buyer, old_status, EscrowStatus::AwaitingBuyerVetoDecision);
        
        Self::record_status_history(&env, escrow_id, EscrowStatus::AwaitingBuyerVetoDecision);
        Self::save_escrow(&env, escrow_id, &escrow);
        events::emit_seller_transfer_proposed(&env, escrow_id, seller, new_seller, veto_deadline);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Buyer vetoes the seller transfer, refunding themselves and setting status to Refunded.
    pub fn veto_seller_transfer(env: Env, buyer: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        buyer.require_auth();
        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");
        if escrow.buyer != buyer {
            panic_with_error!(&env, EscrowErrorExt4::OnlyBuyerCanVeto);
        }
        if escrow.status != EscrowStatus::AwaitingBuyerVetoDecision {
            panic_with_error!(&env, EscrowErrorExt4::NoPendingSellerTransfer);
        }
        let amount = escrow.amount;
        Self::transfer_to_buyers(&env, &escrow, amount, escrow_id);
        let old_status = escrow.status;
        escrow.status = EscrowStatus::Refunded;
        
        // #578: Update active dispute count
        Self::update_dispute_count(&env, &escrow.buyer, old_status, EscrowStatus::Refunded);
        
        Self::record_status_history(&env, escrow_id, EscrowStatus::Refunded);
        Self::save_escrow(&env, escrow_id, &escrow);
        env.storage()
            .persistent()
            .remove(&DataKey2::SellerTransferProposal(escrow_id));
        events::emit_seller_transfer_vetoed(&env, escrow_id, buyer, amount);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Admin sets the number of ledgers the buyer has to veto a seller transfer.
    pub fn set_seller_transfer_veto_window(env: Env, admin: Address, window_ledgers: u32) {
        Self::require_not_paused(&env);
        admin.require_auth();
        let stored_admin: Address = env
            .storage()
            .instance()
            .get(&DataKey::Admin)
            .expect("Not initialized");
        if admin != stored_admin {
            panic_with_error!(&env, EscrowErrorExt4::OnlyAdminCanSetVetoWindow);
        }
        env.storage()
            .instance()
            .set(&DataKey2::SellerTransferVetoWindow, &window_ledgers);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Finalizes a pending seller transfer once the veto window has passed.
    pub fn finalize_seller_transfer(env: Env, escrow_id: u32) {
        Self::expire_seller_transfer_veto(env, escrow_id);
    }

    /// Returns (avg_score_x100, total_ratings) for an address.
    /// avg_score_x100 = (total_score * 100) / count, or 0 if no ratings.
    pub fn get_reputation(env: Env, address: Address) -> (u32, u32) {
        let score_key = DataKey2::RatingScore(address);
        let (total_score, count): (u64, u32) = env
            .storage()
            .persistent()
            .get(&score_key)
            .unwrap_or((0u64, 0u32));
        if count == 0 {
            return (0, 0);
        }
        let avg_x100 = ((total_score * 100) / count as u64) as u32;
        (avg_x100, count)
    }

    /// #1256: Returns (avg_score_x100, rating_count) for a buyer or seller.
    /// Same encoding as `get_reputation`: average is scaled by 100, (0, 0) if unrated.
    pub fn get_party_rating(env: Env, party: Address) -> (u32, u32) {
        Self::get_reputation(env, party)
    }

    // ── #332: Milestone BPS Progressive Release ───────────────────────────────

    /// Create an escrow divided into named milestones with proportional BPS payouts.
    /// `milestones[i].release_bps` values must sum to exactly 10 000.
    /// The full `amount` is transferred from buyer into the contract up front.
    pub fn create_bps_milestone_escrow(
        env: Env,
        buyer: Address,
        seller: Address,
        arbiter: Address,
        amount: i128,
        token: Address,
        deadline: u64,
        milestones: Vec<MilestoneInput>,
    ) -> u32 {
        buyer.require_auth();

        if milestones.is_empty() {
            panic_with_error!(&env, EscrowErrorExt::AtLeastOneMilestoneRequired);
        }
        if milestones.len() > MAX_MILESTONES {
            panic_with_error!(&env, EscrowErrorExt::TooManyMilestones);
        }

        // Validate release_bps sum == 10 000
        let mut total_bps: u32 = 0;
        for i in 0..milestones.len() {
            let m = milestones.get(i).unwrap();
            if m.release_bps == 0 {
                panic_with_error!(&env, EscrowErrorExt4::ReleaseBpsMustBePositiveEachMilestone);
            }
            total_bps = total_bps.saturating_add(m.release_bps);
        }
        if total_bps != 10_000 {
            panic_with_error!(&env, EscrowErrorExt4::MilestoneReleaseBpsMustSumTo10000);
        }
        if amount <= 0 {
            panic_with_error!(&env, EscrowError::EscrowAmountMustBePositive);
        }

        // #1252: validate optional per-milestone deadlines and late penalties.
        for i in 0..milestones.len() {
            let m = milestones.get(i).unwrap();
            if let Some(milestone_deadline) = m.deadline {
                if milestone_deadline <= env.ledger().timestamp() {
                    panic_with_error!(&env, EscrowError::DeadlineMustBeFuture);
                }
            }
            if m.late_penalty_bps > 10_000 {
                panic_with_error!(&env, EscrowErrorExt3::PenaltyCannotExceed10000Bps);
            }
        }

        let request = EscrowCreateRequest {
            seller,
            arbiter,
            amount,
            token,
            deadline,
            metadata_hash: None,
            sellers: Vec::new(&env),
            auto_renew: false,
            renewal_count: 0,
            buyer_inactivity_secs: 0,
            min_lock_until: None,
            release_base: None,
            release_quote: None,
            release_comparison: None,
            release_threshold_price: None,
            arbiter_fee_bps: None,
            dispute_default_winner: None,
            auto_renew_max_renewals: None,

            auto_renew_interval_ledgers: None,
        };
        let escrow_id = Self::create_escrow_core(&env, &buyer, request);

        // Convert MilestoneInput → MilestoneState (all Pending, no hashes yet)
        let mut states: Vec<MilestoneState> = Vec::new(&env);
        for i in 0..milestones.len() {
            let m = milestones.get(i).unwrap();
            states.push_back(MilestoneState {
                name: m.name,
                release_bps: m.release_bps,
                description_hash: m.description_hash,
                status: MilestoneStateStatus::Pending,
                delivery_hash: None,
                rejection_hash: None,
                deadline: m.deadline,
                late_penalty_bps: m.late_penalty_bps,
                submitted_late: false,
            });
        }

        env.storage()
            .persistent()
            .set(&DataKey2::EscrowMilestonesV2(escrow_id), &states);
        env.storage().persistent().extend_ttl(
            &DataKey2::EscrowMilestonesV2(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        escrow_id
    }

    /// Seller marks a milestone as delivered by submitting a delivery hash.
    /// The milestone must be in `Pending` or `Rejected` state.
    pub fn submit_milestone(
        env: Env,
        seller: Address,
        escrow_id: u32,
        milestone_index: u32,
        delivery_hash: BytesN<32>,
    ) {
        seller.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");
        if escrow.seller != seller {
            panic_with_error!(&env, EscrowErrorExt4::OnlyEscrowSellerMaySubmitMilestones);
        }
        if escrow.status != EscrowStatus::Active {
            panic_with_error!(&env, EscrowError::EscrowIsNotActive);
        }

        let mut states: Vec<MilestoneState> = env
            .storage()
            .persistent()
            .get(&DataKey2::EscrowMilestonesV2(escrow_id))
            .expect("No BPS milestones for this escrow");

        if milestone_index >= states.len() {
            panic_with_error!(&env, EscrowErrorExt::MilestoneIndexOutRange);
        }
        let mut state = states.get(milestone_index).unwrap();
        if state.status != MilestoneStateStatus::Pending
            && state.status != MilestoneStateStatus::Rejected
        {
            panic_with_error!(&env, EscrowErrorExt4::MilestoneMustBePendingOrRejectedToSubmit);
        }

        state.status = MilestoneStateStatus::Submitted;
        state.delivery_hash = Some(delivery_hash.clone());
        state.rejection_hash = None;
        // #1252: late submissions are accepted but flagged for the penalty at approval.
        state.submitted_late = match state.deadline {
            Some(milestone_deadline) => env.ledger().timestamp() > milestone_deadline,
            None => false,
        };
        states.set(milestone_index, state);

        env.storage()
            .persistent()
            .set(&DataKey2::EscrowMilestonesV2(escrow_id), &states);
        env.storage().persistent().extend_ttl(
            &DataKey2::EscrowMilestonesV2(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_milestone_submitted(&env, escrow_id, milestone_index, delivery_hash);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Buyer (or arbiter) approves a submitted milestone, releasing its
    /// proportional share (`amount * release_bps / 10_000`) to the seller.
    /// The final milestone releases any rounding remainder.
    pub fn approve_proportional_milestone(
        env: Env,
        caller: Address,
        escrow_id: u32,
        milestone_index: u32,
    ) {
        caller.require_auth();

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");
        if caller != escrow.buyer && caller != escrow.arbiter {
            panic_with_error!(&env, EscrowErrorExt::OnlyBuyerOrArbiterCanApproveMilestones);
        }
        if escrow.status != EscrowStatus::Active {
            panic_with_error!(&env, EscrowError::EscrowIsNotActive);
        }

        let mut states: Vec<MilestoneState> = env
            .storage()
            .persistent()
            .get(&DataKey2::EscrowMilestonesV2(escrow_id))
            .expect("No BPS milestones for this escrow");

        if milestone_index >= states.len() {
            panic_with_error!(&env, EscrowErrorExt::MilestoneIndexOutRange);
        }
        let mut state = states.get(milestone_index).unwrap();
        if state.status != MilestoneStateStatus::Submitted {
            panic_with_error!(&env, EscrowErrorExt4::MilestoneMustBeSubmittedBeforeApproval);
        }

        // Calculate release amount using bps; final milestone gets remainder
        let is_last = milestone_index == states.len() - 1;
        let gross_amount = if is_last {
            // Sum already-released amounts to compute remainder
            let mut already_released: i128 = 0;
            for i in 0..states.len() - 1 {
                let s = states.get(i).unwrap();
                if s.status == MilestoneStateStatus::Approved {
                    already_released += escrow.amount * s.release_bps as i128 / 10_000;
                }
            }
            escrow.amount - already_released
        } else {
            escrow.amount * state.release_bps as i128 / 10_000
        };

        // #1252: a late submission forfeits `late_penalty_bps` of the payout back to the buyer.
        let penalty_bps = state.late_penalty_bps;
        let penalty_amount = if state.submitted_late {
            gross_amount * penalty_bps as i128 / 10_000
        } else {
            0
        };
        let amount_released = gross_amount - penalty_amount;

        let token_client = token::Client::new(&env, &escrow.token);
        token_client.transfer(
            &env.current_contract_address(),
            &escrow.seller,
            &amount_released,
        );
        if penalty_amount > 0 {
            token_client.transfer(
                &env.current_contract_address(),
                &escrow.buyer,
                &penalty_amount,
            );
        }

        state.status = MilestoneStateStatus::Approved;
        states.set(milestone_index, state);

        env.storage()
            .persistent()
            .set(&DataKey2::EscrowMilestonesV2(escrow_id), &states);
        env.storage().persistent().extend_ttl(
            &DataKey2::EscrowMilestonesV2(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        // Auto-transition escrow to Released when all milestones are terminal
        let mut all_terminal = true;
        for i in 0..states.len() {
            let s = states.get(i).unwrap();
            if s.status == MilestoneStateStatus::Pending
                || s.status == MilestoneStateStatus::Submitted
            {
                all_terminal = false;
                break;
            }
        }
        if all_terminal {
            escrow.status = EscrowStatus::Released;
            Self::record_status_history(&env, escrow_id, EscrowStatus::Released);
            Self::save_escrow(&env, escrow_id, &escrow);
        }

        events::emit_milestone_approved(&env, escrow_id, milestone_index, amount_released);
        if penalty_amount > 0 {
            events::emit_milestone_late_penalty_applied(
                &env,
                escrow_id,
                milestone_index,
                penalty_bps,
                penalty_amount,
            );
        }
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Buyer rejects a submitted milestone, returning it to `Pending` state.
    /// The seller can re-submit after addressing the buyer's concerns.
    pub fn reject_milestone(
        env: Env,
        buyer: Address,
        escrow_id: u32,
        milestone_index: u32,
        rejection_hash: BytesN<32>,
    ) {
        buyer.require_auth();

        let escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");
        if escrow.buyer != buyer {
            panic_with_error!(&env, EscrowErrorExt4::OnlyEscrowBuyerMayRejectMilestones);
        }
        if escrow.status != EscrowStatus::Active {
            panic_with_error!(&env, EscrowError::EscrowIsNotActive);
        }

        let mut states: Vec<MilestoneState> = env
            .storage()
            .persistent()
            .get(&DataKey2::EscrowMilestonesV2(escrow_id))
            .expect("No BPS milestones for this escrow");

        if milestone_index >= states.len() {
            panic_with_error!(&env, EscrowErrorExt::MilestoneIndexOutRange);
        }
        let mut state = states.get(milestone_index).unwrap();
        if state.status != MilestoneStateStatus::Submitted {
            panic_with_error!(&env, EscrowErrorExt4::OnlySubmittedMilestoneCanBeRejected);
        }

        state.status = MilestoneStateStatus::Rejected;
        state.rejection_hash = Some(rejection_hash);
        states.set(milestone_index, state);

        env.storage()
            .persistent()
            .set(&DataKey2::EscrowMilestonesV2(escrow_id), &states);
        env.storage().persistent().extend_ttl(
            &DataKey2::EscrowMilestonesV2(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_milestone_rejected(&env, escrow_id, milestone_index);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Read the BPS milestone state schedule for an escrow.
    pub fn get_bps_milestones(env: Env, escrow_id: u32) -> Vec<MilestoneState> {
        env.storage()
            .persistent()
            .get(&DataKey2::EscrowMilestonesV2(escrow_id))
            .expect("No BPS milestones for this escrow")
    }

    // ── #800 / #799 / #797 feature entrypoints ────────────────────────────────

    /// #800: Returns true once accumulated deposits meet/exceed the min funding threshold.
    /// Escrows created without a threshold are always authorized.
    pub fn get_work_authorized(env: Env, escrow_id: u32) -> bool {
        env.storage()
            .persistent()
            .get(&DataKey3::WorkAuthorized(escrow_id))
            .unwrap_or(true)
    }

    /// #799: Return child escrow IDs linked to a parent, paginated as the
    /// slice `[offset, offset + limit)`. An out-of-range `offset` returns an
    /// empty vec rather than panicking.
    pub fn get_child_escrows(env: Env, parent_escrow_id: u32, offset: u32, limit: u32) -> Vec<u32> {
        let children: Vec<u32> = env
            .storage()
            .persistent()
            .get(&DataKey3::ChildEscrows(parent_escrow_id))
            .unwrap_or(Vec::new(&env));

        let total = children.len();
        let start = offset.min(total);
        let end = start.saturating_add(limit).min(total);

        let mut page = Vec::new(&env);
        for i in start..end {
            page.push_back(children.get(i).unwrap());
        }
        page
    }

    /// #799: Aggregate project status derived from all linked child escrows.
    pub fn get_project_status(env: Env, parent_escrow_id: u32) -> ProjectStatus {
        let children: Vec<u32> = env
            .storage()
            .persistent()
            .get(&DataKey3::ChildEscrows(parent_escrow_id))
            .unwrap_or(Vec::new(&env));

        if children.is_empty() {
            return ProjectStatus::InProgress;
        }

        let mut has_dispute = false;
        let mut has_abandoned = false;
        let mut all_released = true;
        let mut all_refunded = true;
        let mut any_open = false;

        for i in 0..children.len() {
            let child_id = children.get(i).unwrap();
            let child: Escrow = env
                .storage()
                .persistent()
                .get(&DataKey::Escrow(child_id))
                .expect("Child escrow not found");

            match child.status {
                EscrowStatus::Disputed | EscrowStatus::PartiallyDisputed => {
                    has_dispute = true;
                    all_released = false;
                    all_refunded = false;
                }
                EscrowStatus::Abandoned => {
                    has_abandoned = true;
                    all_released = false;
                    all_refunded = false;
                }
                EscrowStatus::Released | EscrowStatus::Resolved => {
                    all_refunded = false;
                }
                EscrowStatus::Refunded => {
                    all_released = false;
                }
                _ => {
                    any_open = true;
                    all_released = false;
                    all_refunded = false;
                }
            }
        }

        if has_dispute {
            ProjectStatus::HasDispute
        } else if has_abandoned {
            ProjectStatus::HasAbandoned
        } else if any_open {
            ProjectStatus::InProgress
        } else if all_released {
            ProjectStatus::AllReleased
        } else if all_refunded {
            ProjectStatus::AllRefunded
        } else {
            ProjectStatus::Mixed
        }
    }

    /// #797/#800: Deposit principal into an escrow (including deferred-funding escrows).
    /// Marks the escrow funded and may emit WorkAuthorized when the threshold is crossed.
    pub fn fund_escrow(env: Env, buyer: Address, escrow_id: u32, deposit_amount: i128) {
        Self::require_not_paused(&env);
        buyer.require_auth();

        if deposit_amount <= 0 {
            panic_with_error!(&env, EscrowErrorExt5::DepositAmountMustBePositive);
        }

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if buyer != escrow.buyer {
            panic_with_error!(&env, EscrowErrorExt2::OnlyBuyerCanTopUpEscrow);
        }
        if escrow.status != EscrowStatus::Active && escrow.status != EscrowStatus::AwaitingInspection {
            panic_with_error!(&env, EscrowErrorExt2::EscrowIsNotActiveOrAwaitingInspection);
        }

        let token_client = token::Client::new(&env, &escrow.token);
        token_client.transfer(&buyer, &env.current_contract_address(), &deposit_amount);

        let new_total = escrow.amount + deposit_amount;
        escrow.amount = new_total;
        let topup_entry = TopUpEntry {
            amount: deposit_amount,
            timestamp: env.ledger().timestamp(),
            cumulative_total: new_total,
        };
        escrow.top_up_history.push_back(topup_entry);
        escrow.top_up_acknowledged = false;

        Self::save_escrow(&env, escrow_id, &escrow);

        env.storage()
            .persistent()
            .set(&DataKey3::PrincipalFunded(escrow_id), &true);

        Self::maybe_authorize_work(&env, escrow_id, new_total);
        events::emit_escrow_topped_up(&env, escrow_id, deposit_amount, new_total, buyer);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// #797: Anyone may claim the creation bond for the seller once the funding
    /// deadline elapses without any principal deposit.
    pub fn claim_abandonment_bond(env: Env, escrow_id: u32) {
        Self::require_not_paused(&env);

        let mut escrow: Escrow = env
            .storage()
            .persistent()
            .get(&DataKey::Escrow(escrow_id))
            .expect("Escrow not found");

        if escrow.status != EscrowStatus::Active {
            panic_with_error!(&env, EscrowErrorExt5::EscrowNotAbandonable);
        }

        let funded: bool = env
            .storage()
            .persistent()
            .get(&DataKey3::PrincipalFunded(escrow_id))
            .unwrap_or(true);
        if funded {
            panic_with_error!(&env, EscrowErrorExt5::EscrowAlreadyFunded);
        }

        let deadline_ledger: u32 = env
            .storage()
            .persistent()
            .get(&DataKey3::FundingDeadlineLedger(escrow_id))
            .unwrap_or(0);
        if env.ledger().sequence() < deadline_ledger {
            panic_with_error!(&env, EscrowErrorExt5::FundingDeadlineNotElapsed);
        }

        let bond: i128 = env
            .storage()
            .persistent()
            .get(&DataKey3::CreationBond(escrow_id))
            .unwrap_or(0);
        if bond <= 0 {
            panic_with_error!(&env, EscrowErrorExt5::NoCreationBond);
        }

        let token_client = token::Client::new(&env, &escrow.token);
        token_client.transfer(&env.current_contract_address(), &escrow.seller, &bond);
        env.storage()
            .persistent()
            .remove(&DataKey3::CreationBond(escrow_id));

        escrow.status = EscrowStatus::Abandoned;
        Self::record_status_history(&env, escrow_id, EscrowStatus::Abandoned);
        Self::burn_receipt_if_exists(&env, escrow_id);

        Self::save_escrow(&env, escrow_id, &escrow);

        events::emit_abandonment_bond_claimed(&env, escrow_id, escrow.seller.clone(), bond);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// #800: Flip work authorization exactly once when accumulated deposits cross the threshold.
    fn maybe_authorize_work(env: &Env, escrow_id: u32, accumulated: i128) {
        let already: bool = env
            .storage()
            .persistent()
            .get(&DataKey3::WorkAuthorized(escrow_id))
            .unwrap_or(true);
        if already {
            return;
        }
        let threshold: i128 = env
            .storage()
            .persistent()
            .get(&DataKey3::MinFundingThreshold(escrow_id))
            .unwrap_or(0);
        if threshold > 0 && accumulated >= threshold {
            env.storage()
                .persistent()
                .set(&DataKey3::WorkAuthorized(escrow_id), &true);
            events::emit_work_authorized(env, escrow_id);
        }
    }

    /// #797: Return any remaining creation bond to the buyer and clear storage.
    fn refund_creation_bond_to_buyer(env: &Env, escrow_id: u32, escrow: &Escrow) {
        let bond: i128 = env
            .storage()
            .persistent()
            .get(&DataKey3::CreationBond(escrow_id))
            .unwrap_or(0);
        if bond <= 0 {
            return;
        }
        let token_client = token::Client::new(env, &escrow.token);
        token_client.transfer(&env.current_contract_address(), &escrow.buyer, &bond);
        env.storage()
            .persistent()
            .remove(&DataKey3::CreationBond(escrow_id));
        events::emit_creation_bond_refunded(env, escrow_id, escrow.buyer.clone(), bond);
    }

    // ── #1067: Arbiter Ruling Rationale ──────────────────────────────────────

    /// Returns the finalized ruling for a resolved dispute, including the
    /// verdict split, the arbiter, and the off-chain rationale hash.
    /// Returns `None` when no ruling has been recorded for the escrow.
    pub fn get_ruling(env: Env, escrow_id: u32) -> Option<EscrowRuling> {
        env.storage()
            .persistent()
            .get(&DataKey3::EscrowRuling(escrow_id))
    }

    // ── #1062: Deadline Reminder Keeper Function ──────────────────────────────

    /// Admin: configure the reminder window (seconds before deadline).
    /// Defaults to 48 hours if not explicitly set.
    pub fn set_deadline_reminder_window(env: Env, admin: Address, window_seconds: u64) {
        Self::require_admin(&env, &admin);
        if window_seconds == 0 {
            panic_with_error!(&env, EscrowErrorExt::DeadlineMustBePositive);
        }
        env.storage()
            .instance()
            .set(&DataKey3::DeadlineReminderWindowSeconds, &window_seconds);
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    pub fn get_deadline_reminder_window(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&DataKey3::DeadlineReminderWindowSeconds)
            .unwrap_or(48 * 60 * 60) // default: 48 hours
    }

    /// Keeper-callable function that emits `EscrowDeadlineApproaching` events
    /// for escrows whose deadline falls within the configured reminder window.
    ///
    /// - Escrows that are not Active are skipped.
    /// - At most one reminder is emitted per escrow (deduplicated via
    ///   `DataKey3::DeadlineReminderSent`).
    /// - The batch is capped at `DEFAULT_MAX_BATCH_ESCROWS` (10) entries.
    ///
    /// No auth required — any keeper/bot may trigger this.
    pub fn emit_deadline_reminders(env: Env, escrow_ids: Vec<u64>) {
        Self::require_not_paused(&env);

        let cap = env
            .storage()
            .instance()
            .get(&DataKey2::MaxEscrowBatchSize)
            .unwrap_or(DEFAULT_MAX_BATCH_ESCROWS);

        let window_seconds: u64 = env
            .storage()
            .instance()
            .get(&DataKey3::DeadlineReminderWindowSeconds)
            .unwrap_or(48 * 60 * 60);

        let now = env.ledger().timestamp();
        let mut processed: u32 = 0;

        for raw_id in escrow_ids.iter() {
            if processed >= cap {
                break;
            }

            let escrow_id = raw_id as u32;

            // Only Active escrows need reminders
            let maybe_escrow: Option<Escrow> = env
                .storage()
                .persistent()
                .get(&DataKey::Escrow(escrow_id));
            let escrow = match maybe_escrow {
                Some(e) => e,
                None => continue,
            };

            if escrow.status != EscrowStatus::Active {
                continue;
            }

            // Deadline must be in the future but within the reminder window
            if escrow.deadline <= now {
                continue;
            }
            if escrow.deadline > now + window_seconds {
                continue;
            }

            // Suppress duplicate reminders
            if env
                .storage()
                .persistent()
                .has(&DataKey3::DeadlineReminderSent(escrow_id))
            {
                continue;
            }

            // Mark as reminded (TTL covers the deadline window + some buffer)
            env.storage()
                .persistent()
                .set(&DataKey3::DeadlineReminderSent(escrow_id), &true);
            env.storage().persistent().extend_ttl(
                &DataKey3::DeadlineReminderSent(escrow_id),
                PERSISTENT_LIFETIME_THRESHOLD,
                PERSISTENT_BUMP_AMOUNT,
            );

            events::emit_escrow_deadline_approaching(&env, escrow_id, escrow.deadline);
            processed += 1;
        }

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    // ── #1097: Deployment Manifest View ──────────────────────────────────────

    /// Returns a snapshot of the core deployment state: version, admin,
    /// paused flag, and linked contract addresses.  Read-only and cheap.
    pub fn get_manifest(env: Env) -> EscrowManifest {
        let version: u32 = env
            .storage()
            .instance()
            .get(&DataKey::ContractVersion)
            .unwrap_or(1);
        let admin: Option<Address> = env.storage().instance().get(&DataKey::Admin);
        let paused: bool = env
            .storage()
            .instance()
            .get(&DataKey::Paused)
            .unwrap_or(false);
        let token_whitelist: Option<Address> = env
            .storage()
            .instance()
            .get(&DataKey::TokenWhitelistContract);
        let oracle: Option<Address> = env.storage().instance().get(&DataKey::OracleAddress);
        let insurance_token: Option<Address> =
            env.storage().instance().get(&DataKey::InsuranceToken);

        EscrowManifest {
            version,
            admin,
            paused,
            token_whitelist_contract: token_whitelist,
            oracle_contract: oracle,
            insurance_token,
        }
    }

    // ── Multi-Asset Escrow ───────────────────────────────────────────────────

    /// Create an escrow that locks several distinct tokens at once under one
    /// buyer/seller agreement. Funds for every asset in `assets` are pulled
    /// from the buyer immediately. Partial release, release, refund and dispute
    /// resolution act on all assets together.
    ///
    /// `sellers` must be empty (single-seller mode, wrapped at 10 000 bps) or
    /// a list of up to 5 `(address, bps)` pairs summing to exactly 10 000 bps.
    pub fn create_multi_asset_escrow(
        env: Env,
        buyer: Address,
        seller: Address,
        sellers: Vec<(Address, u32)>,
        arbiter: Address,
        assets: Vec<AssetAllocation>,
        deadline: u64,
        metadata_hash: Option<BytesN<32>>,
    ) -> u32 {
        Self::require_not_paused(&env);
        buyer.require_auth();

        if deadline <= env.ledger().timestamp() {
            panic_with_error!(&env, EscrowError::DeadlineMustBeFuture);
        }

        if assets.is_empty() {
            panic_with_error!(&env, EscrowErrorExt5::AssetListCannotBeEmpty);
        }
        if assets.len() > MAX_ASSETS_PER_MULTI_ASSET_ESCROW {
            panic_with_error!(&env, EscrowErrorExt5::TooManyAssetsInEscrow);
        }

        let mut seen_tokens: Vec<Address> = Vec::new(&env);
        for i in 0..assets.len() {
            let asset = assets.get(i).unwrap();
            if asset.amount <= 0 {
                panic_with_error!(&env, EscrowErrorExt5::AssetAmountMustBePositive);
            }
            if seen_tokens.contains(&asset.token) {
                panic_with_error!(&env, EscrowErrorExt5::DuplicateTokenInAssetList);
            }
            seen_tokens.push_back(asset.token.clone());
        }

        let resolved_sellers: Vec<(Address, u32)> = if sellers.is_empty() {
            let mut v = Vec::new(&env);
            v.push_back((seller.clone(), 10_000u32));
            v
        } else {
            if sellers.len() > 5 {
                panic_with_error!(&env, EscrowError::Maximum5SellersAllowed);
            }
            let mut total_bps: u32 = 0;
            for i in 0..sellers.len() {
                let (_, bps) = sellers.get(i).unwrap();
                total_bps += bps;
            }
            if total_bps != 10_000 {
                panic_with_error!(&env, EscrowError::SellerAllocationsMustSumTo10000Bps);
            }
            sellers
        };

        // Pull every asset from the buyer into the contract.
        for i in 0..assets.len() {
            let asset = assets.get(i).unwrap();
            let token_client = token::Client::new(&env, &asset.token);
            token_client.transfer(&buyer, &env.current_contract_address(), &asset.amount);
        }

        let escrow_id = Self::next_multi_asset_escrow_id(&env);
        let now = env.ledger().timestamp();

        let escrow = MultiAssetEscrow {
            id: escrow_id,
            buyer: buyer.clone(),
            arbiter: arbiter.clone(),
            assets: assets.clone(),
            sellers: resolved_sellers,
            status: EscrowStatus::Active,
            created_at: now,
            deadline,
            metadata_hash,
        };

        env.storage()
            .persistent()
            .set(&DataKey3::MultiAssetEscrow(escrow_id), &escrow);
        env.storage().persistent().extend_ttl(
            &DataKey3::MultiAssetEscrow(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_multi_asset_escrow_created(
            &env,
            escrow_id,
            buyer,
            arbiter,
            assets.len(),
            deadline,
        );

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);

        escrow_id
    }

    /// Release every asset in a multi-asset escrow to its seller(s), split by
    /// each seller's bps share. Callable by the buyer or the arbiter.
    pub fn release_multi_asset_escrow(env: Env, caller: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        caller.require_auth();

        let mut escrow: MultiAssetEscrow = env
            .storage()
            .persistent()
            .get(&DataKey3::MultiAssetEscrow(escrow_id))
            .expect("Multi-asset escrow not found");

        if !Self::is_open_multi_asset_status(escrow.status) {
            panic_with_error!(&env, EscrowErrorExt5::MultiAssetEscrowNotActive);
        }
        if caller != escrow.buyer && caller != escrow.arbiter {
            panic_with_error!(&env, EscrowErrorExt5::OnlyBuyerOrArbiterCanReleaseMultiAssetEscrow);
        }

        Self::transfer_multi_asset_to_sellers(&env, &escrow);

        escrow.status = EscrowStatus::Released;
        env.storage()
            .persistent()
            .set(&DataKey3::MultiAssetEscrow(escrow_id), &escrow);
        env.storage().persistent().extend_ttl(
            &DataKey3::MultiAssetEscrow(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_multi_asset_escrow_released(&env, escrow_id, escrow.assets.len());

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Refund every asset in a multi-asset escrow back to the buyer.
    /// The arbiter may refund at any time; the buyer may self-refund only
    /// after the escrow's deadline has passed.
    pub fn refund_multi_asset_escrow(env: Env, caller: Address, escrow_id: u32) {
        Self::require_not_paused(&env);
        caller.require_auth();

        let mut escrow: MultiAssetEscrow = env
            .storage()
            .persistent()
            .get(&DataKey3::MultiAssetEscrow(escrow_id))
            .expect("Multi-asset escrow not found");

        if !Self::is_open_multi_asset_status(escrow.status) {
            panic_with_error!(&env, EscrowErrorExt5::MultiAssetEscrowNotActive);
        }
        if caller != escrow.buyer && caller != escrow.arbiter {
            panic_with_error!(&env, EscrowErrorExt5::OnlyBuyerOrArbiterCanRefundMultiAssetEscrow);
        }
        if caller == escrow.buyer && env.ledger().timestamp() < escrow.deadline {
            panic_with_error!(&env, EscrowErrorExt5::RefundNotYetAvailableBeforeDeadline);
        }

        for i in 0..escrow.assets.len() {
            let asset = escrow.assets.get(i).unwrap();
            let token_client = token::Client::new(&env, &asset.token);
            token_client.transfer(&env.current_contract_address(), &escrow.buyer, &asset.amount);
        }

        escrow.status = EscrowStatus::Refunded;
        env.storage()
            .persistent()
            .set(&DataKey3::MultiAssetEscrow(escrow_id), &escrow);
        env.storage().persistent().extend_ttl(
            &DataKey3::MultiAssetEscrow(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_multi_asset_escrow_refunded(&env, escrow_id, escrow.assets.len());

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Release `release_bps` (1–10 000) of every asset in a multi-asset escrow to
    /// its seller(s). Each asset's released share is `amount * release_bps / 10_000`
    /// (rounded down, so any remainder stays escrowed) and is split across sellers
    /// the same way as a full release. Callable by the buyer or the arbiter. The
    /// escrow becomes `Released` once every asset is fully paid out.
    pub fn partial_release_multi_asset(env: Env, caller: Address, escrow_id: u32, release_bps: u32) {
        Self::require_not_paused(&env);
        caller.require_auth();

        let mut escrow: MultiAssetEscrow = env
            .storage()
            .persistent()
            .get(&DataKey3::MultiAssetEscrow(escrow_id))
            .expect("Multi-asset escrow not found");

        if !Self::is_open_multi_asset_status(escrow.status) {
            panic_with_error!(&env, EscrowErrorExt5::MultiAssetEscrowNotActive);
        }
        if caller != escrow.buyer && caller != escrow.arbiter {
            panic_with_error!(&env, EscrowErrorExt5::OnlyBuyerOrArbiterCanReleaseMultiAssetEscrow);
        }
        if release_bps == 0 || release_bps > 10_000 {
            panic_with_error!(&env, EscrowErrorExt8::MultiAssetReleaseBpsOutOfRange);
        }

        let mut fully_paid = true;
        for i in 0..escrow.assets.len() {
            let mut asset = escrow.assets.get(i).unwrap();
            let release_amount = asset.amount * release_bps as i128 / 10_000;
            Self::transfer_amount_to_sellers(&env, &asset.token, release_amount, &escrow.sellers);
            asset.amount -= release_amount;
            if asset.amount > 0 {
                fully_paid = false;
            }
            escrow.assets.set(i, asset);
        }

        escrow.status = if fully_paid {
            EscrowStatus::Released
        } else {
            EscrowStatus::PartiallyReleased
        };
        env.storage()
            .persistent()
            .set(&DataKey3::MultiAssetEscrow(escrow_id), &escrow);
        env.storage().persistent().extend_ttl(
            &DataKey3::MultiAssetEscrow(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_multi_asset_escrow_partially_released(&env, escrow_id, release_bps);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Open a dispute on a multi-asset escrow, freezing it until the arbiter
    /// resolves it with `resolve_multi_asset_dispute`. Callable by the buyer or
    /// any of the escrow's sellers.
    pub fn dispute_multi_asset_escrow(env: Env, caller: Address, escrow_id: u32, reason: String) {
        Self::require_not_paused(&env);
        caller.require_auth();

        let mut escrow: MultiAssetEscrow = env
            .storage()
            .persistent()
            .get(&DataKey3::MultiAssetEscrow(escrow_id))
            .expect("Multi-asset escrow not found");

        if !Self::is_open_multi_asset_status(escrow.status) {
            panic_with_error!(&env, EscrowErrorExt5::MultiAssetEscrowNotActive);
        }

        let mut is_party = caller == escrow.buyer;
        for i in 0..escrow.sellers.len() {
            if escrow.sellers.get(i).unwrap().0 == caller {
                is_party = true;
            }
        }
        if !is_party {
            panic_with_error!(&env, EscrowErrorExt8::OnlyBuyerOrSellerCanDisputeMultiAssetEscrow);
        }

        let old_status = escrow.status;
        escrow.status = EscrowStatus::Disputed;
        Self::update_dispute_count(&env, &escrow.buyer, old_status, escrow.status);

        env.storage()
            .persistent()
            .set(&DataKey3::MultiAssetEscrow(escrow_id), &escrow);
        env.storage().persistent().extend_ttl(
            &DataKey3::MultiAssetEscrow(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_multi_asset_escrow_disputed(&env, escrow_id, caller, reason);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Arbiter resolves a disputed multi-asset escrow. `buyer_percent` (0–100) of
    /// every asset's remaining balance goes to the buyer (rounded down); the rest
    /// is split across sellers by bps, with dust going to the first seller.
    pub fn resolve_multi_asset_dispute(
        env: Env,
        arbiter: Address,
        escrow_id: u32,
        buyer_percent: u32,
        rationale_hash: BytesN<32>,
    ) {
        Self::require_not_paused(&env);
        arbiter.require_auth();

        if buyer_percent > 100 {
            panic_with_error!(&env, EscrowErrorExt::BuyerPercentMustBeBetween0And100);
        }

        let mut escrow: MultiAssetEscrow = env
            .storage()
            .persistent()
            .get(&DataKey3::MultiAssetEscrow(escrow_id))
            .expect("Multi-asset escrow not found");

        if escrow.status != EscrowStatus::Disputed {
            panic_with_error!(&env, EscrowErrorExt8::MultiAssetEscrowNotDisputed);
        }
        if arbiter != escrow.arbiter {
            panic_with_error!(&env, EscrowErrorExt8::OnlyArbiterCanResolveMultiAssetDispute);
        }

        for i in 0..escrow.assets.len() {
            let asset = escrow.assets.get(i).unwrap();
            let buyer_share = asset.amount * buyer_percent as i128 / 100;
            if buyer_share > 0 {
                let client = token::Client::new(&env, &asset.token);
                client.transfer(&env.current_contract_address(), &escrow.buyer, &buyer_share);
            }
            Self::transfer_amount_to_sellers(
                &env,
                &asset.token,
                asset.amount - buyer_share,
                &escrow.sellers,
            );
        }

        let old_status = escrow.status;
        escrow.status = EscrowStatus::Resolved;
        Self::update_dispute_count(&env, &escrow.buyer, old_status, escrow.status);

        env.storage()
            .persistent()
            .set(&DataKey3::MultiAssetEscrow(escrow_id), &escrow);
        env.storage().persistent().extend_ttl(
            &DataKey3::MultiAssetEscrow(escrow_id),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );

        events::emit_multi_asset_dispute_resolved(&env, escrow_id, arbiter, buyer_percent, rationale_hash);

        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Fetch a multi-asset escrow by ID.
    pub fn get_multi_asset_escrow(env: Env, escrow_id: u32) -> MultiAssetEscrow {
        env.storage()
            .persistent()
            .get(&DataKey3::MultiAssetEscrow(escrow_id))
            .expect("Multi-asset escrow not found")
    }

}

#[cfg(test)]
mod test;

#[cfg(test)]
mod test_dispute_timeout;

#[cfg(test)]
mod test_token_whitelist;

#[cfg(test)]
mod test_payout_swap;

#[cfg(test)]
mod test_cooling_off;

#[cfg(test)]
mod test_seller_veto;

#[cfg(test)]
mod test_inspector;
#[cfg(test)]
mod test_milestone_bps;
#[cfg(test)]
mod test_bounty_board;
#[cfg(test)]
mod test_bounty_milestone;
#[cfg(test)]
mod test_multi_buyer;

#[cfg(test)]
mod test_dispute_count;

#[cfg(test)]
mod test_auto_renewal;

#[cfg(test)]
mod test_multiparty_approval;

#[cfg(test)]
mod test_funding_features;

#[cfg(test)]
mod test_veto_override_window;
#[cfg(test)]
mod test_evidence_request;

#[cfg(test)]
mod test_conditional_release;

#[cfg(test)]
mod test_multi_seller;

#[cfg(test)]
mod test_fee_sponsorship;

#[cfg(test)]
mod test_escrow_template;

#[cfg(test)]
mod test_response_reminders;

#[cfg(test)]
mod test_extend_deadline;

#[cfg(test)]
mod test_multi_asset_escrow;

#[cfg(test)]
mod test_revision_requests;

#[cfg(test)]
mod test_escrow_details;

#[cfg(test)]
mod test_reputation_fee_discount;

#[cfg(test)]
mod test_buyer_dispute_cap;

#[cfg(test)]
mod test_token_protocol_fee;
