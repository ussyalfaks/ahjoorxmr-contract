#![no_std]
use soroban_sdk::{
    contract, contracterror, contractimpl, contracttype, panic_with_error, token, xdr::ToXdr,
    Address, Bytes, BytesN, Env, Map, String, Symbol, Vec,
};

const INSTANCE_LIFETIME_THRESHOLD: u32 = 100_000;
const INSTANCE_BUMP_AMOUNT: u32 = 120_000;

const PERSISTENT_LIFETIME_THRESHOLD: u32 = 100_000;
const PERSISTENT_BUMP_AMOUNT: u32 = 120_000;

const SUSPENSION_HISTORY_LIMIT: u32 = 10;
const MAX_BATCH_ADD_TOKENS: u32 = 20;

/// #589: Default/maximum page size for `get_whitelisted_tokens`.
const DEFAULT_WHITELIST_PAGE_SIZE: u32 = 50;

/// #588: Maximum allowed `period_ledgers` for a token quota (~30 days at 5s ledgers).
const MAX_QUOTA_PERIOD_LEDGERS: u32 = 518_400;

/// Companion fix: maximum allowed `to_ledger - from_ledger` window for `get_token_volume`.
/// Bounded to keep the per-ledger storage-read loop within the host's CPU/memory budget.
const MAX_VOLUME_QUERY_RANGE: u32 = 500;

/// #540: fixed number of aggregate buckets covering a quota period. Keeps
/// `record_token_volume`'s cost constant regardless of `period_ledgers`
/// instead of scaling linearly with it.
const VOLUME_AGG_BUCKET_COUNT: u32 = 24;

/// #1302 / #1303: Maximum page size for `get_tokens_due_for_review` and
/// `get_change_log`.
#[cfg(feature = "contract")]
const MAX_VIEW_PAGE_SIZE: u32 = 50;

/// #1300: Minimal SEP-40 price oracle client: only `lastprice` is needed.
#[cfg(feature = "contract")]
mod oracle {
    use crate::{OracleAsset, PriceData};
    use soroban_sdk::{contractclient, Env};

    #[allow(dead_code)]
    #[contractclient(name = "PriceOracleClient")]
    pub trait PriceOracleInterface {
        fn lastprice(env: Env, asset: OracleAsset) -> Option<PriceData>;
    }
}

#[contracterror]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    NotInitialized = 1,
    AlreadyInitialized = 2,
    Unauthorized = 3,
    TokenAlreadyWhitelisted = 4,
    TokenNotWhitelisted = 5,
    QuotaExceeded = 6,
    TokenAlreadyHasQuota = 7,
    TokenHasNoQuota = 8,
    SuspensionExtensionOverflow = 9,
    RiskTierNotDefined = 10,
    TokenAlreadyDeprecated = 11,
    TokenNotDeprecated = 12,
    InvalidSunsetLedger = 13,
    RemovalAlreadyScheduled = 14,
    RemovalNotScheduled = 15,
    RemovalNotYetActive = 16,
    InvalidCategory = 17,
    /// #1185: Asset code must be 1-12 ASCII alphanumeric characters.
    InvalidAssetCode = 18,
    /// #1185: Asset issuer must be a Stellar account (G...) address.
    InvalidAssetIssuer = 19,
    /// #1185: Token address is not the SAC derived from asset code + issuer.
    AssetAddressMismatch = 20,
    /// Address is already a governance curator.
    CuratorAlreadyExists = 21,
    /// Address is not a governance curator.
    CuratorNotFound = 22,
    /// Curator already has the maximum number of open listing proposals.
    CuratorProposalLimitReached = 23,
    /// Curator open-proposal limit must be at least 1.
    InvalidCuratorLimit = 24,
    /// #1299: Listing fee amount must be positive and the treasury must not
    /// be this contract.
    InvalidListingFee = 25,
    /// #1301: The token has no peg configuration.
    TokenNotPegged = 26,
    /// #1301: Peg target must be positive, the max deviation within
    /// 1..=10_000 bps and the max price age non-zero.
    InvalidPegConfig = 27,
    /// #1301: The oracle returned no usable price for the pegged token.
    OraclePriceUnavailable = 28,
    /// #1301: The oracle price is older than the peg's max price age.
    OraclePriceStale = 29,
    /// #1300: Max oracle price age must be greater than zero.
    InvalidMaxPriceAge = 30,
    /// #1302: Listing review period must be greater than zero.
    InvalidReviewPeriod = 31,
    /// #1302: Token has no listing review period configured.
    ReviewPeriodNotSet = 32,
    /// #1304: Clawback-enabled asset listed without the explicit opt-in.
    ClawbackOptInRequired = 33,
    /// #1304: Issuer flags are not a valid Stellar combination
    /// (clawback requires auth-revocable).
    InvalidAssetFlags = 34,
    /// #1304: Declared AUTH_REQUIRED flag disagrees with what the SAC reports.
    AssetFlagsMismatch = 35,
    /// The pause registry reports the protocol (or this contract) as paused.
    ProtocolPaused = 36,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TokenQuota {
    pub max_volume_per_period: i128,
    pub period_ledgers: u32,
    /// Maximum amount allowed per transaction. None means no per-transaction limit.
    pub max_per_transaction: Option<i128>,
}

/// #540: one slot of the fixed-size rolling window used by `record_token_volume`.
/// `bucket_id` is `ledger / bucket_span`; a slot is live (counted toward the
/// current period total) only while `current_bucket_id - bucket_id` is less
/// than `VOLUME_AGG_BUCKET_COUNT`, otherwise it holds stale volume from a
/// previous cycle through this slot and is ignored.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VolumeAggBucket {
    pub bucket_id: u32,
    pub volume: i128,
}

pub type TokenSuspension = SuspensionRecord;

#[contracttype]
#[derive(Clone)]
pub struct SuspensionRecord {
    pub expiry_ledger: u32,
    pub reason_hash: BytesN<32>,
}

/// Who applied a suspension recorded in the suspension history.
#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SuspensionActor {
    Admin,
    Guardian,
    /// #1301: Applied by `check_peg` when a pegged token's oracle price
    /// deviates beyond its limit. Only the admin can lift it.
    DepegMonitor,
}

#[contracttype]
#[derive(Clone)]
pub struct SuspensionHistoryEntry {
    pub start_ledger: u32,
    pub expiry_ledger: u32,
    pub reason_hash: BytesN<32>,
    pub actor: SuspensionActor,
    pub suspended_by: Address,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TierLimits {
    pub name: soroban_sdk::String,
    pub max_single_tx_amount: i128,
    pub max_daily_volume: i128,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TokenMetadata {
    pub decimals: u32,
    pub symbol: soroban_sdk::String,
    pub logo_hash: BytesN<32>,
    pub canonical_oracle: Option<Address>,
}

/// #1185: Classic Stellar asset backing a Stellar Asset Contract (SAC) token.
/// Recorded when the token is listed with `add_sac_token`, after checking
/// that the token address is the SAC derived from `asset_code` + `issuer`.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AssetIdentity {
    pub asset_code: String,
    pub issuer: Address,
}

/// #1304: Issuer account flags of a classic asset backing a SAC token,
/// recorded when the token is listed with `add_sac_token`. A clawback-enabled
/// asset lets its issuer pull funds out of escrows and ROSCA pools; an
/// auth-required (or revocable) asset lets the issuer freeze balances.
#[contracttype]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SacAssetFlags {
    /// `AUTH_REQUIRED_FLAG`: holders need issuer authorization.
    pub auth_required: bool,
    /// `AUTH_REVOCABLE_FLAG`: the issuer can revoke authorization (freeze).
    pub auth_revocable: bool,
    /// `AUTH_IMMUTABLE_FLAG`: the issuer's flags can never change.
    pub auth_immutable: bool,
    /// `AUTH_CLAWBACK_ENABLED_FLAG`: the issuer can claw back balances.
    pub clawback_enabled: bool,
}

/// #1300: Price returned by a token's canonical oracle (SEP-40 `PriceData`).
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PriceData {
    pub price: i128,
    /// Unix timestamp (seconds) of the price update.
    pub timestamp: u64,
}

/// #1300: Asset identifier passed to the oracle's `lastprice` (SEP-40 `Asset`).
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OracleAsset {
    Stellar(Address),
    Other(Symbol),
}

/// #1302: Periodic re-approval schedule for a listed token. Once
/// `review_due_ledger` is reached the listing has expired: the token keeps
/// working for existing positions but is rejected for new ones until the
/// admin calls `reapprove_token`.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ListingReview {
    pub review_period_ledgers: u32,
    pub last_approved_ledger: u32,
    pub review_due_ledger: u32,
}

/// #1303: Kind of change recorded in the whitelist change log.
#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WhitelistAction {
    Added,
    Removed,
    Suspended,
    SuspensionLifted,
    SuspensionExtended,
    Deprecated,
    Undeprecated,
    /// A deprecated token reached its sunset ledger and was delisted.
    Sunset,
    /// Tier id assigned to the token.
    TierAssigned(u32),
    /// #1302: Listing re-approved after review.
    Reapproved,
}

/// #1303: One entry of the whitelist change log.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WhitelistChange {
    /// Position in the log, starting at 0.
    pub id: u32,
    pub token: Address,
    pub action: WhitelistAction,
    /// Who made the change. Changes executed by multisig, governance or the
    /// contract itself (lazy sunset) record the contract's own address.
    pub actor: Address,
    pub ledger: u32,
}

/// Deprecation state of a whitelisted token. A deprecated token must not be
/// used for new positions (see `is_token_allowed_for_new`) but remains valid
/// for existing ones until `sunset_ledger`, after which it is delisted.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TokenDeprecation {
    pub deprecated_at_ledger: u32,
    pub sunset_ledger: u32,
}

/// Timelocked removal request for a token. Allows admin to schedule token
/// removal with a delay period, during which the removal can be cancelled.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TokenRemovalRequest {
    pub token: Address,
    pub scheduled_at_ledger: u32,
    pub removal_ledger: u32,
    pub requester: Address,
    pub reason_hash: BytesN<32>,
}

/// Token category for organizing and filtering tokens
#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TokenCategory {
    Stablecoin = 1,
    Native = 2,
    Wrapped = 3,
    Governance = 4,
    Utility = 5,
    Synthetic = 6,
    Collateral = 7,
    Yield = 8,
    Bridged = 9,
    Other = 10,
}

/// Result of a contract-level allowlist lookup.
///
/// Not represented as `Option<Option<u32>>`: the SDK's blanket `Option<T>`
/// Val conversion collapses `None` (outer, absent) and `Some(None)` (inner,
/// permanent) to the same `Val::VOID` when crossing the contract-call
/// boundary, making the two states indistinguishable to callers.
#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContractTokenEntry {
    Absent,
    Permanent,
    Expires(u32),
}

#[contracttype]
#[derive(Clone)]
pub enum DataKey {
    Admin,
    ProposedAdmin,
    WhitelistedTokens,
    /// O(1) membership index for a whitelisted token. Each entry is its own
    /// storage key so lookups don't pay for deserializing the full
    /// WhitelistedTokens Vec, which is retained only for enumeration.
    WhitelistMembership(Address),
    SuspensionRecord(Address),
    ContractTokenAllowlist(Address, Address),
    /// Most recently configured token for a contract via `set_contract_token`.
    ContractTokenLatest(Address),
    SuspensionHistory(Address),
    TokenQuota(Address),
    TokenVolumeBucket(Address, u32),
    /// #540: fixed-size aggregate bucket slot (token, slot_index) used to
    /// track rolling period volume without iterating every ledger.
    TokenVolumeAggBucket(Address, u32),
    RiskTier(u32),
    TokenTier(Address),
    TokenLimitOverride(Address),
    TokenMetadata(Address),
    ProposalCounter,
    GovernanceToken,
    MinProposalStake,
    VotingWindowLedgers,
    EnactmentDelayLedgers,
    QuorumBps,
    ListingProposal(u32),
    VoteRecord(u32, Address),
    VoteWeightSnapshot(u32, Address),
    TokenDeprecation(Address),
    /// Emergency guardian: may only apply capped, timed suspensions.
    Guardian,
    /// Maximum suspension length (ledgers) the guardian may apply.
    MaxGuardianSuspensionLedgers,
    /// Number of tokens with a `TokenDeprecation` entry. Lets whitelist
    /// lookups skip the deprecation read when nothing is deprecated. Absent
    /// on contracts initialized before this key existed, in which case the
    /// read is always performed.
    DeprecatedTokenCount,
    /// Timelocked token removal request for a given token
    TokenRemovalRequest(Address),
    /// Category assigned to a token for filtering and organization
    TokenCategory(Address),
    /// Index of tokens by category: (category, sequential_index) -> token
    CategoryTokenList(TokenCategory, u32),
    /// Count of tokens in each category
    CategoryTokenCount(TokenCategory),
    /// Whitelist version counter incremented on any whitelist modification
    /// for cache invalidation purposes.
    WhitelistVersion,
    /// #1182: M-of-N multisig config governing listing, removal and tier changes.
    MultisigConfig,
    /// #1182: Monotonic counter for multisig proposals.
    MultisigProposalCounter,
    /// #1182: Multisig proposal keyed by id.
    MultisigProposal(u32),
    /// #1183: Allowed swap pair (canonical lower address, higher address) -> max slippage bps.
    SwapPair(Address, Address),
    /// #1185: Verified classic-asset identity (code + issuer) of a SAC token.
    AssetIdentity(Address),
    /// Trusted curator whose listing proposals skip `MinProposalStake`.
    Curator(Address),
    /// Number of the curator's stake-free proposals that are still open
    /// (`Active` or `PendingEnactment`).
    CuratorOpenProposals(Address),
    /// Curator that sponsored a stake-free proposal, keyed by proposal id.
    /// Removed when the proposal reaches a terminal status.
    CuratorProposal(u32),
    /// Maximum open stake-free proposals per curator.
    CuratorMaxOpenProposals,
    /// Token that integrators should migrate to from a deprecated token
    /// (e.g. bridged USDC -> native USDC). Survives the sunset so the pointer
    /// is still readable after the old token is delisted; cleared by
    /// `undeprecate_token` or when the old token is re-added.
    TokenReplacement(Address),
    /// #1298: Optional `ahjoor-pause-registry` consulted by state-changing calls.
    PauseRegistry,
}

/// Storage keys added after `DataKey` reached the contract spec's 50-variant
/// limit for a union type.
#[contracttype]
#[derive(Clone)]
pub enum DataKey2 {
    /// #1300: Max age (seconds) of the canonical oracle price for a token.
    MaxPriceAge(Address),
    /// #1300: Present while a token's oracle price is known to be stale, so
    /// `TokenPriceStale` is emitted only once per staleness episode.
    PriceStale(Address),
    /// #1302: Re-approval schedule for a token.
    ListingReview(Address),
    /// #1302: `Map<Address, u32>` of every token with a review period to its
    /// `review_due_ledger`, so the due-for-review view is a single read.
    ReviewDueIndex,
    /// #1303: Number of entries in the whitelist change log.
    ChangeLogCount,
    /// #1303: Whitelist change log entry keyed by id.
    ChangeLogEntry(u32),
    /// #1304: Issuer flags recorded for a SAC token by `add_sac_token`.
    SacAssetFlags(Address),
    /// #1304: When true, clawback-enabled assets can only be listed with
    /// `allow_clawback = true`.
    RequireClawbackOptIn,
}

#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProposalStatus {
    Active = 0,
    PendingEnactment = 1,
    Enacted = 2,
    Failed = 3,
    Vetoed = 4,
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ListingProposal {
    pub proposal_id: u32,
    pub token: Address,
    pub proposer: Address,
    pub rationale_hash: BytesN<32>,
    pub voting_deadline_ledger: u32,
    pub approve_weight: i128,
    pub reject_weight: i128,
    pub status: ProposalStatus,
    pub enactment_deadline_ledger: u32,
}

/// #1182: Maximum number of multisig signers.
#[cfg(feature = "contract")]
const MAX_MULTISIG_SIGNERS: u32 = 20;

/// #1182: Signer set and approval threshold for whitelist changes.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MultisigConfig {
    pub signers: Vec<Address>,
    pub threshold: u32,
}

/// #1182: A whitelist change that requires `threshold` signer approvals.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MultisigAction {
    AddToken(Address),
    RemoveToken(Address),
    AssignTier(Address, u32),
}

/// #1182: Pending or executed multisig proposal.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MultisigProposal {
    pub id: u32,
    pub proposer: Address,
    pub action: MultisigAction,
    pub approvals: Vec<Address>,
    pub executed: bool,
    pub created_ledger: u32,
}

const DEFAULT_VOTING_WINDOW_LEDGERS: u32 = 120_960;
const DEFAULT_ENACTMENT_DELAY_LEDGERS: u32 = 34_560;
const DEFAULT_QUORUM_BPS: u32 = 5_000;
/// Minimum governance-token balance required to propose when `set_min_proposal_stake` was never called.
const DEFAULT_MIN_PROPOSAL_STAKE: i128 = 1;
/// Maximum open stake-free proposals per curator when not configured.
const DEFAULT_CURATOR_MAX_OPEN_PROPOSALS: u32 = 3;

mod events;
mod client;
pub mod listing_fee;
pub mod peg;
#[cfg(test)]
mod test;
#[cfg(test)]
mod test_listing_fee;
#[cfg(test)]
mod test_peg;
#[cfg(test)]
mod test_contract_allowlist;
#[cfg(test)]
mod test_governance;
#[cfg(test)]
mod test_suspension;
#[cfg(test)]
mod test_deprecation;
#[cfg(test)]
mod test_replacement;
#[cfg(test)]
mod test_guardian;
#[cfg(test)]
mod test_multisig;
#[cfg(test)]
mod test_swap_pair;
#[cfg(test)]
mod test_asset_identity;
#[cfg(test)]
mod test_curator;
#[cfg(test)]
mod test_token_removal;
#[cfg(test)]
mod test_price_staleness;
#[cfg(test)]
mod test_listing_review;
#[cfg(test)]
mod test_change_log;
#[cfg(test)]
mod test_sac_flags;

pub use client::TokenWhitelistClient;
pub use listing_fee::ListingFeeConfig;
pub use peg::PegConfig;
#[cfg(feature = "contract")]
use listing_fee::ListingFeeKey;
#[cfg(feature = "contract")]
use peg::PegKey;

#[cfg(feature = "contract")]
#[contract]
pub struct TokenWhitelistContract;

#[cfg(feature = "contract")]
#[contractimpl]
impl TokenWhitelistContract {
    pub fn initialize(env: Env, admin: Address) {
        if env.storage().instance().has(&DataKey::Admin) {
            panic!("Already initialized");
        }
        env.storage().instance().set(&DataKey::Admin, &admin);
        env.storage().instance().set(&DataKey::DeprecatedTokenCount, &0u32);
        env.storage().instance().set(&DataKey::WhitelistVersion, &0u64);
        let empty_vec: Vec<Address> = Vec::new(&env);
        env.storage().persistent().set(&DataKey::WhitelistedTokens, &empty_vec);
        env.storage().persistent().extend_ttl(
            &DataKey::WhitelistedTokens,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        events::emit_contract_initialized(&env, admin);
    }

    pub fn add_token(env: Env, admin: Address, token: Address) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        Self::require_no_multisig(&env);
        Self::do_add_token(&env, token, admin);
    }

    fn do_add_token(env: &Env, token: Address, admin: Address) {
        let env = env.clone();
        let membership_key = DataKey::WhitelistMembership(token.clone());
        if env.storage().persistent().has(&membership_key) {
            panic!("Token already whitelisted");
        }
        let mut whitelist: Vec<Address> = env
            .storage().persistent()
            .get(&DataKey::WhitelistedTokens)
            .unwrap_or_else(|| Vec::new(&env));
        whitelist.push_back(token.clone());
        env.storage().persistent().set(&DataKey::WhitelistedTokens, &whitelist);
        env.storage().persistent().extend_ttl(
            &DataKey::WhitelistedTokens,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        env.storage().persistent().set(&membership_key, &true);
        env.storage().persistent().extend_ttl(
            &membership_key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        // A re-listed token is live again, so a replacement pointer left
        // over from an earlier deprecation no longer applies.
        env.storage().persistent().remove(&DataKey::TokenReplacement(token.clone()));
        Self::increment_whitelist_version(&env);
        Self::log_change(&env, &token, WhitelistAction::Added, &admin);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        events::emit_token_whitelisted(&env, token, admin);
    }

    /// Onboard multiple tokens in a single transaction. Admin-gated.
    /// Reverts before adding any token if the batch is empty, exceeds the
    /// length cap, or contains a token already on the whitelist.
    pub fn batch_add_tokens(env: Env, admin: Address, tokens: Vec<Address>) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        Self::require_no_multisig(&env);
        if tokens.is_empty() {
            panic!("Batch cannot be empty");
        }
        if tokens.len() > MAX_BATCH_ADD_TOKENS {
            panic!("Batch size exceeds maximum allowed");
        }
        let mut whitelist: Vec<Address> = env
            .storage().persistent()
            .get(&DataKey::WhitelistedTokens)
            .unwrap_or_else(|| Vec::new(&env));
        for token in tokens.iter() {
            for existing_token in whitelist.iter() {
                if existing_token == token {
                    panic!("Token already whitelisted");
                }
            }
            whitelist.push_back(token.clone());
        }
        env.storage().persistent().set(&DataKey::WhitelistedTokens, &whitelist);
        env.storage().persistent().extend_ttl(
            &DataKey::WhitelistedTokens,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        Self::increment_whitelist_version(&env);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        for token in tokens.iter() {
            Self::log_change(&env, &token, WhitelistAction::Added, &admin);
            events::emit_token_whitelisted(&env, token, admin.clone());
        }
    }

    /// Delists `token` and clears its per-token state (quota, tier,
    /// limit override, metadata, suspension record) so a later `add_token`
    /// for the same address starts clean. `TokenVolumeBucket` /
    /// `TokenVolumeAggBucket` entries are intentionally left in place: they
    /// are keyed by `(token, ledger/bucket)` and expire via TTL like any
    /// other persistent entry, so leaving them costs nothing and avoids an
    /// unbounded sweep over historical buckets here.
    pub fn remove_token(env: Env, admin: Address, token: Address) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        Self::require_no_multisig(&env);
        Self::do_remove_token(&env, token, admin);
    }

    fn do_remove_token(env: &Env, token: Address, admin: Address) {
        let env = env.clone();
        let membership_key = DataKey::WhitelistMembership(token.clone());
        if !env.storage().persistent().has(&membership_key) {
            panic!("Token not whitelisted");
        }
        Self::delist_token_storage(&env, &token);
        Self::increment_whitelist_version(&env);
        Self::log_change(&env, &token, WhitelistAction::Removed, &admin);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        events::emit_token_delisted(&env, token, admin);
    }

    pub fn set_risk_tier(env: Env, admin: Address, tier_id: u32, name: soroban_sdk::String, max_single_tx_amount: i128, max_daily_volume: i128) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        let limits = TierLimits { name: name.clone(), max_single_tx_amount, max_daily_volume };
        env.storage().instance().set(&DataKey::RiskTier(tier_id), &limits);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        events::emit_risk_tier_defined(&env, tier_id, name, max_single_tx_amount);
    }

    pub fn assign_token_tier(env: Env, admin: Address, token: Address, tier_id: u32) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        Self::require_no_multisig(&env);
        Self::do_assign_tier(&env, token, tier_id, admin);
    }

    fn do_assign_tier(env: &Env, token: Address, tier_id: u32, actor: Address) {
        let env = env.clone();
        if env.storage().instance().get::<_, TierLimits>(&DataKey::RiskTier(tier_id)).is_none() {
            panic!("RiskTierNotDefined");
        }
        env.storage().persistent().set(&DataKey::TokenTier(token.clone()), &tier_id);
        env.storage().persistent().extend_ttl(&DataKey::TokenTier(token.clone()), PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        Self::log_change(&env, &token, WhitelistAction::TierAssigned(tier_id), &actor);
        events::emit_token_tier_assigned(&env, token, tier_id);
    }

    pub fn set_token_limit_override(env: Env, admin: Address, token: Address, max_single_tx_amount: i128, max_daily_volume: i128) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        let limits = TierLimits { name: soroban_sdk::String::from_str(&env, "override"), max_single_tx_amount, max_daily_volume };
        env.storage().persistent().set(&DataKey::TokenLimitOverride(token.clone()), &limits);
        env.storage().persistent().extend_ttl(&DataKey::TokenLimitOverride(token.clone()), PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        events::emit_token_limit_override_set(&env, token);
    }

    pub fn get_token_tier_limits(env: Env, token: Address) -> TierLimits {
        if let Some(override_limits) = env.storage().persistent().get::<_, TierLimits>(&DataKey::TokenLimitOverride(token.clone())) {
            return override_limits;
        }
        if let Some(tier_id) = env.storage().persistent().get::<_, u32>(&DataKey::TokenTier(token.clone())) {
            if let Some(limits) = env.storage().instance().get::<_, TierLimits>(&DataKey::RiskTier(tier_id)) {
                return limits;
            }
        }
        if let Some(limits) = env.storage().instance().get::<_, TierLimits>(&DataKey::RiskTier(1u32)) {
            return limits;
        }
        TierLimits { name: soroban_sdk::String::from_str(&env, "tier-default"), max_single_tx_amount: 0, max_daily_volume: 0 }
    }

    /// Get the raw risk-tier definition for `tier_id`.
    /// Returns `None` if the tier was never defined.
    pub fn get_risk_tier(env: Env, tier_id: u32) -> Option<TierLimits> {
        env.storage().instance().get(&DataKey::RiskTier(tier_id))
    }

    /// Get the raw tier id assigned to `token` via `assign_token_tier`.
    /// Returns `None` if no tier was ever assigned.
    pub fn get_token_tier(env: Env, token: Address) -> Option<u32> {
        env.storage().persistent().get(&DataKey::TokenTier(token))
    }

    /// Get the raw per-token limit override set via `set_token_limit_override`.
    /// Returns `None` if no override is in effect for `token`.
    pub fn get_token_limit_override(env: Env, token: Address) -> Option<TierLimits> {
        env.storage().persistent().get(&DataKey::TokenLimitOverride(token))
    }

    pub fn set_token_metadata(env: Env, admin: Address, token: Address, decimals: u32, symbol: soroban_sdk::String, logo_hash: BytesN<32>, canonical_oracle: Option<Address>) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        let md = TokenMetadata { decimals, symbol: symbol.clone(), logo_hash, canonical_oracle };
        env.storage().persistent().set(&DataKey::TokenMetadata(token.clone()), &md);
        env.storage().persistent().extend_ttl(&DataKey::TokenMetadata(token.clone()), PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        events::emit_token_metadata_set(&env, token, symbol, decimals);
    }

    pub fn get_token_metadata(env: Env, token: Address) -> TokenMetadata {
        if !env.storage().persistent().has(&DataKey::WhitelistMembership(token.clone())) {
            panic!("TokenNotWhitelisted");
        }
        env.storage().persistent().get(&DataKey::TokenMetadata(token)).expect("Metadata not set")
    }

    pub fn update_token_decimals(env: Env, admin: Address, token: Address, decimals: u32) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        let mut md: TokenMetadata = env.storage().persistent().get(&DataKey::TokenMetadata(token.clone())).expect("Metadata not set");
        md.decimals = decimals;
        env.storage().persistent().set(&DataKey::TokenMetadata(token.clone()), &md);
        env.storage().persistent().extend_ttl(&DataKey::TokenMetadata(token.clone()), PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        events::emit_token_metadata_set(&env, token, md.symbol.clone(), md.decimals);
    }

    pub fn get_all_token_metadata(env: Env, offset: u32, limit: u32) -> Vec<TokenMetadata> {
        let whitelist: Vec<Address> = env.storage().persistent().get(&DataKey::WhitelistedTokens).unwrap_or_else(|| Vec::new(&env));
        let wlen = whitelist.len() as usize;
        let start = offset as usize;
        let mut l = limit.min(50) as usize;
        if start >= wlen { return Vec::new(&env); }
        if start + l > wlen { l = wlen - start; }
        let mut res = Vec::new(&env);
        for i in start..start + l {
            let t = whitelist.get(i as u32).unwrap();
            if let Some(md) = env.storage().persistent().get::<_, TokenMetadata>(&DataKey::TokenMetadata(t.clone())) {
                res.push_back(md);
            }
        }
        res
    }

    /// #1185: List a Stellar Asset Contract token for a classic asset. The
    /// token address must be the SAC derived from `asset_code` + `issuer`,
    /// so a look-alike contract cannot be listed under a known asset's name.
    /// The verified identity is stored and readable via `get_asset_identity`.
    ///
    /// #1304: `issuer_flags` are the issuer account's flags and are recorded
    /// for the token (`get_sac_asset_flags`). Contracts cannot read account
    /// entries, so the admin supplies them from the ledger; the contract
    /// validates the combination and, when the SAC is deployed, checks
    /// `auth_required` against what the SAC itself reports. If
    /// `set_require_clawback_opt_in(true)` is in effect, a clawback-enabled
    /// asset is only listed when `allow_clawback` is `true`.
    pub fn add_sac_token(
        env: Env,
        admin: Address,
        token: Address,
        asset_code: String,
        issuer: Address,
        issuer_flags: SacAssetFlags,
        allow_clawback: bool,
    ) {
        admin.require_auth();
        Self::require_admin(&env, &admin);
        Self::require_no_multisig(&env);
        let expected = Self::derive_sac_address(&env, &asset_code, &issuer);
        if expected != token {
            panic_with_error!(&env, Error::AssetAddressMismatch);
        }
        Self::validate_sac_asset_flags(&env, &token, &issuer_flags);
        if issuer_flags.clawback_enabled
            && !allow_clawback
            && Self::get_require_clawback_opt_in(env.clone())
        {
            panic_with_error!(&env, Error::ClawbackOptInRequired);
        }
        Self::do_add_token(&env, token.clone(), admin);
        let identity = AssetIdentity { asset_code: asset_code.clone(), issuer: issuer.clone() };
        let key = DataKey::AssetIdentity(token.clone());
        env.storage().persistent().set(&key, &identity);
        env.storage().persistent().extend_ttl(&key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        let flags_key = DataKey2::SacAssetFlags(token.clone());
        env.storage().persistent().set(&flags_key, &issuer_flags);
        env.storage().persistent().extend_ttl(&flags_key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        events::emit_asset_identity_set(&env, token.clone(), asset_code, issuer);
        events::emit_sac_asset_flags_recorded(&env, token, issuer_flags);
    }

    /// #1304: Rejects flag combinations Stellar does not allow, and a
    /// declared `auth_required` that contradicts the deployed SAC.
    ///
    /// The SAC's `authorized(addr)` for a contract address with no balance
    /// entry is `!AUTH_REQUIRED` of the issuer, read live from the ledger.
    /// This contract is not meant to hold SAC balances, so its own address
    /// is used as the probe.
    /// The check is skipped if the SAC is not deployed yet (or its issuer
    /// account is missing), since there is then nothing to read.
    fn validate_sac_asset_flags(env: &Env, token: &Address, flags: &SacAssetFlags) {
        if flags.clawback_enabled && !flags.auth_revocable {
            panic_with_error!(env, Error::InvalidAssetFlags);
        }
        let sac = token::StellarAssetClient::new(env, token);
        if let Ok(Ok(authorized)) = sac.try_authorized(&env.current_contract_address()) {
            if authorized == flags.auth_required {
                panic_with_error!(env, Error::AssetFlagsMismatch);
            }
        }
    }

    /// #1304: Issuer flags recorded when `token` was listed with
    /// `add_sac_token`. `None` for tokens listed by address alone.
    pub fn get_sac_asset_flags(env: Env, token: Address) -> Option<SacAssetFlags> {
        env.storage().persistent().get(&DataKey2::SacAssetFlags(token))
    }

    /// #1304: Require (`true`) or stop requiring (`false`) the explicit
    /// `allow_clawback` opt-in to list clawback-enabled assets. Admin-gated.
    pub fn set_require_clawback_opt_in(env: Env, admin: Address, required: bool) {
        admin.require_auth();
        Self::require_admin(&env, &admin);
        env.storage().instance().set(&DataKey2::RequireClawbackOptIn, &required);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        events::emit_clawback_opt_in_requirement_set(&env, admin, required);
    }

    /// #1304: Whether listing a clawback-enabled asset needs the explicit
    /// opt-in. Defaults to `false`.
    pub fn get_require_clawback_opt_in(env: Env) -> bool {
        env.storage().instance().get(&DataKey2::RequireClawbackOptIn).unwrap_or(false)
    }

    /// #1185: Verified classic-asset identity of a SAC token listed with
    /// `add_sac_token`. `None` for tokens listed by address alone.
    pub fn get_asset_identity(env: Env, token: Address) -> Option<AssetIdentity> {
        env.storage().persistent().get(&DataKey::AssetIdentity(token))
    }

    /// #1185: Address of the Stellar Asset Contract for the classic asset
    /// `asset_code` issued by `issuer`. Builds the `Asset` XDR
    /// (`CreditAlphanum4` for 1-4 character codes, `CreditAlphanum12` for
    /// 5-12) and asks the host for its deterministic contract id.
    fn derive_sac_address(env: &Env, asset_code: &String, issuer: &Address) -> Address {
        let code_len = asset_code.len();
        if code_len == 0 || code_len > 12 {
            panic_with_error!(env, Error::InvalidAssetCode);
        }
        let mut code = [0u8; 12];
        asset_code.copy_into_slice(&mut code[..code_len as usize]);
        for b in code[..code_len as usize].iter() {
            if !b.is_ascii_alphanumeric() {
                panic_with_error!(env, Error::InvalidAssetCode);
            }
        }

        // ScVal::Address XDR: [0,0,0,18] ScVal type, [0,0,0,0] ScAddress::Account,
        // [0,0,0,0] PublicKeyTypeEd25519, then the 32-byte key.
        let issuer_xdr = issuer.clone().to_xdr(env);
        let account_header = Bytes::from_array(env, &[0, 0, 0, 18, 0, 0, 0, 0, 0, 0, 0, 0]);
        if issuer_xdr.len() != 44 || issuer_xdr.slice(0..12) != account_header {
            panic_with_error!(env, Error::InvalidAssetIssuer);
        }

        let mut asset = Bytes::new(env);
        if code_len <= 4 {
            asset.extend_from_array(&[0, 0, 0, 1]); // ASSET_TYPE_CREDIT_ALPHANUM4
            asset.extend_from_slice(&code[..4]);
        } else {
            asset.extend_from_array(&[0, 0, 0, 2]); // ASSET_TYPE_CREDIT_ALPHANUM12
            asset.extend_from_slice(&code);
        }
        asset.extend_from_array(&[0, 0, 0, 0]); // PUBLIC_KEY_TYPE_ED25519
        asset.append(&issuer_xdr.slice(12..44));
        env.deployer().with_stellar_asset(asset).deployed_address()
    }

    /// Returns the current whitelist version. The version is incremented
    /// whenever the whitelist is modified (tokens added or removed), allowing
    /// consumers to invalidate caches.
    pub fn get_whitelist_version(env: Env) -> u64 {
        env.storage().instance().get(&DataKey::WhitelistVersion).unwrap_or(0)
    }

    /// Increments the whitelist version counter for cache invalidation.
    fn increment_whitelist_version(env: &Env) {
        let current: u64 = env.storage().instance().get(&DataKey::WhitelistVersion).unwrap_or(0);
        env.storage().instance().set(&DataKey::WhitelistVersion, &(current + 1));
    }

    /// Check if a token is in the global whitelist (ignores suspension).
    /// O(1): backed by a per-token storage key, not a scan of the full list.
    /// A deprecated token stays whitelisted until its sunset ledger; once the
    /// sunset has passed it is lazily delisted and this returns `false`.
    pub fn is_whitelisted(env: Env, token: Address) -> bool {
        if !env.storage().persistent().has(&DataKey::WhitelistMembership(token.clone())) {
            return false;
        }
        !Self::apply_sunset_if_due(&env, &token)
    }

    /// Check if a token is allowed (whitelist + suspension check).
    /// O(1): backed by a per-token storage key, not a scan of the full list.
    pub fn is_token_allowed(env: Env, token: Address) -> bool {
        let membership_key = DataKey::WhitelistMembership(token.clone());
        if !env.storage().persistent().has(&membership_key) {
            return false;
        }
        if Self::apply_sunset_if_due(&env, &token) {
            return false;
        }
        env.storage().persistent().extend_ttl(
            &membership_key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        let maybe_record: Option<SuspensionRecord> = env
            .storage().persistent()
            .get(&DataKey::SuspensionRecord(token.clone()));
        if let Some(record) = maybe_record {
            let current_ledger = env.ledger().sequence();
            if current_ledger < record.expiry_ledger {
                return false;
            }
            env.storage().persistent().remove(&DataKey::SuspensionRecord(token.clone()));
            events::emit_token_auto_reinstated(&env, token, current_ledger);
        }
        true
    }

    /// Create-time check for consuming contracts: like `is_token_allowed` but
    /// also returns `false` for a deprecated token, so it can no longer be
    /// used to open new escrows, subscriptions, ROSCA groups, etc. Existing
    /// positions should keep using `is_token_allowed`, which accepts a
    /// deprecated token until its sunset ledger.
    ///
    /// #1302: a token whose listing review has expired is treated the same
    /// way: rejected here, still accepted by `is_token_allowed`, until the
    /// admin calls `reapprove_token`.
    pub fn is_token_allowed_for_new(env: Env, token: Address) -> bool {
        if !Self::is_token_allowed(env.clone(), token.clone()) {
            return false;
        }
        if env.storage().persistent().has(&DataKey::TokenDeprecation(token.clone())) {
            return false;
        }
        !Self::listing_expired(&env, &token)
    }

    /// Combined usability check: returns `true` only if the token is whitelisted,
    /// not suspended, not deprecated, its listing review (#1302) has not
    /// expired, it passes quota checks (if configured) and, when a max price
    /// age is configured (#1300), its canonical-oracle price is fresh.
    /// This is the most comprehensive check for whether a token can be used
    /// in a new transaction or position.
    pub fn is_token_usable(env: Env, token: Address) -> bool {
        // First check basic allowance (whitelist + suspension)
        if !Self::is_token_allowed(env.clone(), token.clone()) {
            return false;
        }

        // Check deprecation status
        if env.storage().persistent().has(&DataKey::TokenDeprecation(token.clone())) {
            return false;
        }

        // #1302: an expired listing is usable for existing positions only.
        if Self::listing_expired(&env, &token) {
            return false;
        }

        // Check if token has quota restrictions and if they're exceeded.
        // `bucket_span` is clamped to 1 as in `record_token_volume`: quota
        // periods shorter than `VOLUME_AGG_BUCKET_COUNT` ledgers would
        // otherwise divide by zero.
        let quota_key = DataKey::TokenQuota(token.clone());
        if let Some(quota) = env.storage().persistent().get::<_, TokenQuota>(&quota_key) {
            let bucket_span = (quota.period_ledgers / VOLUME_AGG_BUCKET_COUNT).max(1);
            let current_bucket_id = env.ledger().sequence() / bucket_span;
            let total_volume = Self::sum_live_volume_buckets(&env, &token, current_bucket_id);
            // If quota is already exceeded, token is not usable
            if total_volume >= quota.max_volume_per_period {
                return false;
            }
        }

        // #1300: oracle staleness (checked last: it is a cross-contract call).
        Self::check_price_freshness(&env, &token)
    }

    /// Marks a whitelisted token as deprecated. The token is rejected by
    /// `is_token_allowed_for_new` immediately, stays valid for
    /// `is_token_allowed` / `is_whitelisted` until `sunset_ledger`, and is
    /// then lazily delisted. Admin-gated.
    ///
    /// `replacement` optionally names the token integrators should migrate
    /// to; it must be a different, whitelisted, non-deprecated token. Read it
    /// back with `get_replacement_token`.
    pub fn deprecate_token(
        env: Env,
        admin: Address,
        token: Address,
        sunset_ledger: u32,
        replacement: Option<Address>,
    ) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        if !env.storage().persistent().has(&DataKey::WhitelistMembership(token.clone())) {
            panic!("Token not whitelisted");
        }
        let key = DataKey::TokenDeprecation(token.clone());
        if env.storage().persistent().has(&key) {
            panic!("Token already deprecated");
        }
        let current_ledger = env.ledger().sequence();
        if sunset_ledger <= current_ledger {
            panic!("sunset_ledger must be in the future");
        }
        if let Some(ref r) = replacement {
            if *r == token {
                panic!("Replacement cannot be the deprecated token");
            }
            if !env.storage().persistent().has(&DataKey::WhitelistMembership(r.clone())) {
                panic!("Replacement token not whitelisted");
            }
            if env.storage().persistent().has(&DataKey::TokenDeprecation(r.clone())) {
                panic!("Replacement token is deprecated");
            }
        }
        env.storage().persistent().set(
            &key,
            &TokenDeprecation { deprecated_at_ledger: current_ledger, sunset_ledger },
        );
        env.storage().persistent().extend_ttl(&key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        let replacement_key = DataKey::TokenReplacement(token.clone());
        match replacement {
            Some(ref r) => {
                env.storage().persistent().set(&replacement_key, r);
                env.storage().persistent().extend_ttl(
                    &replacement_key,
                    PERSISTENT_LIFETIME_THRESHOLD,
                    PERSISTENT_BUMP_AMOUNT,
                );
            }
            None => env.storage().persistent().remove(&replacement_key),
        }
        Self::adjust_deprecated_count(&env, true);
        Self::log_change(&env, &token, WhitelistAction::Deprecated, &admin);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        events::emit_token_deprecated(&env, token, admin, sunset_ledger, replacement);
    }

    /// Returns the token integrators should migrate to from `token`, if one
    /// was given to `deprecate_token`. Still answers after the sunset, when
    /// `token` itself has been delisted.
    pub fn get_replacement_token(env: Env, token: Address) -> Option<Address> {
        env.storage().persistent().get(&DataKey::TokenReplacement(token))
    }

    /// Reverts a deprecation, restoring the token's full status. Only
    /// possible before the sunset ledger; afterwards the token has been
    /// (or will lazily be) delisted and must be re-added. Admin-gated.
    pub fn undeprecate_token(env: Env, admin: Address, token: Address) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        let key = DataKey::TokenDeprecation(token.clone());
        let dep: TokenDeprecation = env
            .storage().persistent()
            .get(&key)
            .expect("Token not deprecated");
        if env.ledger().sequence() >= dep.sunset_ledger {
            panic!("Token already sunset");
        }
        env.storage().persistent().remove(&key);
        env.storage().persistent().remove(&DataKey::TokenReplacement(token.clone()));
        Self::adjust_deprecated_count(&env, false);
        Self::log_change(&env, &token, WhitelistAction::Undeprecated, &admin);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        events::emit_token_undeprecated(&env, token, admin);
    }

    /// Returns the deprecation record for `token`, or `None` if it is not
    /// deprecated (or has already been sunset and delisted).
    pub fn get_token_deprecation(env: Env, token: Address) -> Option<TokenDeprecation> {
        env.storage().persistent().get(&DataKey::TokenDeprecation(token))
    }

    /// #589: Returns a bounded page of the whitelist instead of the full list.
    /// `limit` is capped at `DEFAULT_WHITELIST_PAGE_SIZE` (50) per call.
    pub fn get_whitelisted_tokens(env: Env, offset: u32, limit: u32) -> Vec<Address> {
        let whitelist: Vec<Address> = env
            .storage().persistent()
            .get(&DataKey::WhitelistedTokens)
            .unwrap_or_else(|| Vec::new(&env));
        env.storage().persistent().extend_ttl(
            &DataKey::WhitelistedTokens,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        let wlen = whitelist.len();
        let start = offset.min(wlen);
        let l = limit.min(DEFAULT_WHITELIST_PAGE_SIZE).min(wlen - start);
        let mut page = Vec::new(&env);
        for i in start..start + l {
            page.push_back(whitelist.get(i).unwrap());
        }
        page
    }

    pub fn get_admin(env: Env) -> Address {
        env.storage().instance().get(&DataKey::Admin).expect("Contract not initialized")
    }

    /// Returns the pending admin transfer target, or `None` if no transfer
    /// is currently proposed (never proposed, or already accepted).
    pub fn get_proposed_admin(env: Env) -> Option<Address> {
        env.storage().instance().get(&DataKey::ProposedAdmin)
    }

    pub fn propose_admin(env: Env, current_admin: Address, new_admin: Address) {
        Self::require_not_globally_paused(&env);
        current_admin.require_auth();
        Self::require_admin(&env, &current_admin);
        env.storage().instance().set(&DataKey::ProposedAdmin, &new_admin);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        events::emit_admin_transfer_proposed(&env, current_admin, new_admin);
    }

    pub fn accept_admin(env: Env, new_admin: Address) {
        Self::require_not_globally_paused(&env);
        new_admin.require_auth();
        let proposed_admin: Address = env
            .storage().instance()
            .get(&DataKey::ProposedAdmin)
            .expect("No admin transfer proposed");
        if new_admin != proposed_admin {
            panic!("Only proposed admin can accept");
        }
        let old_admin: Address = env
            .storage().instance()
            .get(&DataKey::Admin)
            .expect("Contract not initialized");
        env.storage().instance().set(&DataKey::Admin, &new_admin);
        env.storage().instance().remove(&DataKey::ProposedAdmin);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        events::emit_admin_transferred(&env, old_admin, new_admin);
    }

    pub fn suspend_token_timed(
        env: Env,
        admin: Address,
        token: Address,
        suspend_duration_ledgers: u32,
        reason_hash: BytesN<32>,
    ) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        Self::apply_suspension(
            &env,
            &token,
            suspend_duration_ledgers,
            reason_hash,
            SuspensionActor::Admin,
            &admin,
        );
    }

    /// Emergency suspension by the guardian. Always lasts exactly
    /// `max_guardian_suspension_ledgers`; only the admin can lift or extend
    /// it. The guardian has no other powers.
    pub fn guardian_suspend_token(
        env: Env,
        guardian: Address,
        token: Address,
        reason_hash: BytesN<32>,
    ) {
        Self::require_not_globally_paused(&env);
        guardian.require_auth();
        let stored: Option<Address> = env.storage().instance().get(&DataKey::Guardian);
        if stored != Some(guardian.clone()) {
            panic!("Unauthorized: caller is not guardian");
        }
        let cap: u32 = env
            .storage().instance()
            .get(&DataKey::MaxGuardianSuspensionLedgers)
            .unwrap_or(0);
        if cap == 0 {
            panic!("Guardian suspension cap not set");
        }
        Self::apply_suspension(&env, &token, cap, reason_hash, SuspensionActor::Guardian, &guardian);
    }

    /// Sets (`Some`) or removes (`None`) the emergency guardian. Admin-gated.
    pub fn set_guardian(env: Env, admin: Address, guardian: Option<Address>) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        if let Some(g) = &guardian {
            if Self::is_multisig_signer(&env, g) {
                panic!("GuardianCannotBeMultisigSigner");
            }
        }
        match &guardian {
            Some(g) => env.storage().instance().set(&DataKey::Guardian, g),
            None => env.storage().instance().remove(&DataKey::Guardian),
        }
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        events::emit_guardian_set(&env, admin, guardian);
    }

    pub fn get_guardian(env: Env) -> Option<Address> {
        env.storage().instance().get(&DataKey::Guardian)
    }

    /// Sets `max_guardian_suspension_ledgers`: caps (and fixes) the length of
    /// guardian suspensions. 0 disables guardian suspensions. Admin-gated.
    pub fn set_guardian_suspension_cap(env: Env, admin: Address, ledgers: u32) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        env.storage().instance().set(&DataKey::MaxGuardianSuspensionLedgers, &ledgers);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        events::emit_max_guardian_suspension_set(&env, ledgers);
    }

    pub fn get_guardian_suspension_cap(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::MaxGuardianSuspensionLedgers)
            .unwrap_or(0)
    }

    // ==================== STABLECOIN DEPEG MONITOR (#1301) ====================

    /// Admin: mark a whitelisted `token` as pegged to `target_price` (in the
    /// oracle's price scale) against `quote`, read from `oracle`. `check_peg`
    /// suspends the token once the price deviates by more than
    /// `max_deviation_bps`, using prices at most `max_price_age_secs` old.
    /// Replaces any previous peg configuration for the token.
    pub fn set_token_peg(
        env: Env,
        admin: Address,
        token: Address,
        oracle: Address,
        quote: Address,
        target_price: i128,
        max_deviation_bps: u32,
        max_price_age_secs: u64,
    ) {
        admin.require_auth();
        Self::require_admin(&env, &admin);
        if !Self::is_whitelisted(env.clone(), token.clone()) {
            panic_with_error!(&env, Error::TokenNotWhitelisted);
        }
        if target_price <= 0
            || max_deviation_bps == 0
            || max_deviation_bps > 10_000
            || max_price_age_secs == 0
        {
            panic_with_error!(&env, Error::InvalidPegConfig);
        }
        let key = PegKey::TokenPeg(token.clone());
        env.storage().persistent().set(
            &key,
            &PegConfig {
                oracle: oracle.clone(),
                quote: quote.clone(),
                target_price,
                max_deviation_bps,
                max_price_age_secs,
            },
        );
        env.storage().persistent().extend_ttl(&key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        peg::TokenPegSet {
            token,
            oracle,
            quote,
            target_price,
            max_deviation_bps,
            max_price_age_secs,
        }
        .publish(&env);
    }

    /// Admin: stop monitoring `token`'s peg. Does not lift an active
    /// suspension; use `lift_token_suspension` for that.
    pub fn remove_token_peg(env: Env, admin: Address, token: Address) {
        admin.require_auth();
        Self::require_admin(&env, &admin);
        let key = PegKey::TokenPeg(token.clone());
        if !env.storage().persistent().has(&key) {
            panic_with_error!(&env, Error::TokenNotPegged);
        }
        env.storage().persistent().remove(&key);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        peg::TokenPegRemoved { token }.publish(&env);
    }

    pub fn get_token_peg(env: Env, token: Address) -> Option<PegConfig> {
        env.storage().persistent().get(&PegKey::TokenPeg(token))
    }

    /// Permissionless: reads `token`'s oracle price and, if it deviates from
    /// the peg target by more than the configured limit, suspends the token
    /// with no expiry. Only the admin can reinstate it, with
    /// `lift_token_suspension`. Returns `true` when the token is depegged
    /// (suspended now or already by an earlier check), `false` when the
    /// price is within the peg.
    ///
    /// Fails with `TokenNotPegged`, `TokenNotWhitelisted`,
    /// `OraclePriceUnavailable` (no price, a non-positive price or a failing
    /// oracle) or `OraclePriceStale`, so a missing or old price never
    /// suspends a token.
    pub fn check_peg(env: Env, token: Address) -> bool {
        let peg_key = PegKey::TokenPeg(token.clone());
        let config: PegConfig = env
            .storage().persistent()
            .get(&peg_key)
            .unwrap_or_else(|| panic_with_error!(&env, Error::TokenNotPegged));
        if !Self::is_whitelisted(env.clone(), token.clone()) {
            panic_with_error!(&env, Error::TokenNotWhitelisted);
        }
        let price_data = match peg::PegOracleClient::new(&env, &config.oracle)
            .try_lastprice(&token, &config.quote)
        {
            Ok(Ok(Some(p))) if p.price > 0 => p,
            _ => panic_with_error!(&env, Error::OraclePriceUnavailable),
        };
        let age = env.ledger().timestamp().saturating_sub(price_data.timestamp);
        if age > config.max_price_age_secs {
            panic_with_error!(&env, Error::OraclePriceStale);
        }
        env.storage().persistent().extend_ttl(&peg_key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        if !peg::is_depegged(price_data.price, config.target_price, config.max_deviation_bps) {
            return false;
        }

        let record_key = DataKey::SuspensionRecord(token.clone());
        let existing: Option<SuspensionRecord> = env.storage().persistent().get(&record_key);
        if existing.map(|r| r.expiry_ledger == peg::DEPEG_SUSPENSION_EXPIRY).unwrap_or(false) {
            // Already suspended by an earlier check; waits for the admin.
            return true;
        }
        // Any shorter (timed or guardian) suspension is replaced by one that
        // only the admin can lift.
        let current_ledger = env.ledger().sequence();
        let reason_hash: BytesN<32> = env
            .crypto()
            .sha256(&Bytes::from_slice(&env, b"ahjoor:depeg"))
            .to_bytes();
        env.storage().persistent().set(
            &record_key,
            &SuspensionRecord {
                expiry_ledger: peg::DEPEG_SUSPENSION_EXPIRY,
                reason_hash: reason_hash.clone(),
            },
        );
        env.storage().persistent().extend_ttl(&record_key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        Self::add_to_suspension_history(
            &env,
            &token,
            SuspensionHistoryEntry {
                start_ledger: current_ledger,
                expiry_ledger: peg::DEPEG_SUSPENSION_EXPIRY,
                reason_hash: reason_hash.clone(),
                actor: SuspensionActor::DepegMonitor,
                suspended_by: env.current_contract_address(),
            },
        );
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        peg::TokenDepegged {
            token: token.clone(),
            price: price_data.price,
            target_price: config.target_price,
            deviation_bps: peg::deviation_bps(price_data.price, config.target_price),
            max_deviation_bps: config.max_deviation_bps,
        }
        .publish(&env);
        events::emit_token_suspended(&env, token, peg::DEPEG_SUSPENSION_EXPIRY, reason_hash);
        true
    }

    fn apply_suspension(
        env: &Env,
        token: &Address,
        suspend_duration_ledgers: u32,
        reason_hash: BytesN<32>,
        actor: SuspensionActor,
        suspended_by: &Address,
    ) {
        if !env.storage().persistent().has(&DataKey::WhitelistMembership(token.clone())) {
            panic!("Token not whitelisted");
        }
        let current_ledger = env.ledger().sequence();
        let maybe_existing: Option<SuspensionRecord> = env
            .storage().persistent()
            .get(&DataKey::SuspensionRecord(token.clone()));
        if let Some(existing) = maybe_existing {
            if current_ledger < existing.expiry_ledger {
                panic!("Token already suspended");
            }
        }
        let expiry_ledger = current_ledger + suspend_duration_ledgers;
        env.storage().persistent().set(
            &DataKey::SuspensionRecord(token.clone()),
            &SuspensionRecord { expiry_ledger, reason_hash: reason_hash.clone() },
        );
        env.storage().persistent().extend_ttl(
            &DataKey::SuspensionRecord(token.clone()),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        Self::add_to_suspension_history(
            env,
            token,
            SuspensionHistoryEntry {
                start_ledger: current_ledger,
                expiry_ledger,
                reason_hash: reason_hash.clone(),
                actor,
                suspended_by: suspended_by.clone(),
            },
        );
        Self::log_change(env, token, WhitelistAction::Suspended, suspended_by);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        if actor == SuspensionActor::Guardian {
            events::emit_token_suspended_by_guardian(env, token.clone(), suspended_by.clone(), expiry_ledger);
        }
        events::emit_token_suspended(env, token.clone(), expiry_ledger, reason_hash);
    }

    pub fn lift_token_suspension(env: Env, admin: Address, token: Address) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        let maybe_record: Option<SuspensionRecord> = env
            .storage().persistent()
            .get(&DataKey::SuspensionRecord(token.clone()));
        let record = match maybe_record {
            Some(r) => r,
            None => panic!("No active suspension"),
        };
        let current_ledger = env.ledger().sequence();
        if current_ledger >= record.expiry_ledger {
            panic!("No active suspension");
        }
        env.storage().persistent().remove(&DataKey::SuspensionRecord(token.clone()));
        Self::log_change(&env, &token, WhitelistAction::SuspensionLifted, &admin);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        events::emit_token_suspension_lifted(&env, token, admin, current_ledger);
    }

    pub fn extend_token_suspension(env: Env, admin: Address, token: Address, additional_ledgers: u32) -> Result<(), Error> {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        let maybe_record: Option<SuspensionRecord> = env
            .storage().persistent()
            .get(&DataKey::SuspensionRecord(token.clone()));
        let record = match maybe_record {
            Some(r) => r,
            None => panic!("No active suspension"),
        };
        let current_ledger = env.ledger().sequence();
        if current_ledger >= record.expiry_ledger {
            panic!("No active suspension");
        }
        let new_expiry_ledger = record
            .expiry_ledger
            .checked_add(additional_ledgers)
            .ok_or(Error::SuspensionExtensionOverflow)?;
        env.storage().persistent().set(
            &DataKey::SuspensionRecord(token.clone()),
            &SuspensionRecord {
                expiry_ledger: new_expiry_ledger,
                reason_hash: record.reason_hash,
            },
        );
        env.storage().persistent().extend_ttl(
            &DataKey::SuspensionRecord(token.clone()),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        Self::log_change(&env, &token, WhitelistAction::SuspensionExtended, &admin);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        Ok(())
    }

    pub fn get_token_suspension(env: Env, token: Address) -> Option<SuspensionRecord> {
        let maybe: Option<SuspensionRecord> = env
            .storage().persistent()
            .get(&DataKey::SuspensionRecord(token.clone()));
        if let Some(ref record) = maybe {
            if env.ledger().sequence() >= record.expiry_ledger {
                return None;
            }
        }
        maybe
    }

    pub fn get_suspension_history(env: Env, token: Address) -> Vec<SuspensionHistoryEntry> {
        env.storage().persistent()
            .get(&DataKey::SuspensionHistory(token))
            .unwrap_or_else(|| Vec::new(&env))
    }

    fn add_to_suspension_history(env: &Env, token: &Address, entry: SuspensionHistoryEntry) {
        let mut history: Vec<SuspensionHistoryEntry> = env
            .storage().persistent()
            .get(&DataKey::SuspensionHistory(token.clone()))
            .unwrap_or_else(|| Vec::new(env));
        history.push_back(entry);
        if history.len() > SUSPENSION_HISTORY_LIMIT {
            let start_idx = history.len() - SUSPENSION_HISTORY_LIMIT;
            let mut trimmed: Vec<SuspensionHistoryEntry> = Vec::new(env);
            for i in start_idx..history.len() {
                trimmed.push_back(history.get(i).unwrap());
            }
            history = trimmed;
        }
        env.storage().persistent().set(&DataKey::SuspensionHistory(token.clone()), &history);
        env.storage().persistent().extend_ttl(
            &DataKey::SuspensionHistory(token.clone()),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
    }

    pub fn set_contract_token(
        env: Env,
        admin: Address,
        contract_id: Address,
        token: Address,
        expiry_ledger: Option<u32>,
    ) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        let key = DataKey::ContractTokenAllowlist(contract_id.clone(), token.clone());
        env.storage().persistent().set(&key, &expiry_ledger);
        env.storage().persistent().extend_ttl(&key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        let latest_key = DataKey::ContractTokenLatest(contract_id.clone());
        env.storage().persistent().set(&latest_key, &token);
        env.storage().persistent().extend_ttl(&latest_key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        events::emit_contract_token_allowlist_updated(&env, contract_id, token, true, expiry_ledger);
    }

    pub fn remove_contract_token(env: Env, admin: Address, contract_id: Address, token: Address) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        let key = DataKey::ContractTokenAllowlist(contract_id.clone(), token.clone());
        env.storage().persistent().remove(&key);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        events::emit_contract_token_allowlist_updated(&env, contract_id, token, false, None);
    }

    /// Remove contract-token allowlist entries whose `expiry_ledger` has passed.
    /// Permissionless: safe to call repeatedly, and has no effect on entries
    /// that are still active or already absent.
    pub fn cleanup_allowlist_entries(
        env: Env,
        entries: Vec<(Address, Address)>,
    ) {
        Self::require_not_globally_paused(&env);
        let current_ledger = env.ledger().sequence();
        for (contract_id, token) in entries.iter() {
            let key = DataKey::ContractTokenAllowlist(contract_id.clone(), token.clone());
            if let Some(Some(expiry)) = env.storage().persistent().get::<_, Option<u32>>(&key) {
                if current_ledger >= expiry {
                    env.storage().persistent().remove(&key);
                    events::emit_contract_token_allowlist_updated(&env, contract_id, token, false, None);
                }
            }
        }
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Returns the token most recently configured for `contract_id` via
    /// `set_contract_token`, together with its `expiry_ledger`
    /// (`None` = permanent approval).
    ///
    /// Defaults to `None` if `set_contract_token` was never called for this
    /// contract, or if that entry has since been removed (via
    /// `remove_contract_token` or expiry cleanup). Expired-but-not-cleaned
    /// entries are still returned; use `is_token_allowed_for_contract` for an
    /// effective allow check. For a specific (contract, token) pair use
    /// `get_contract_token_entry`.
    pub fn get_contract_token(env: Env, contract_id: Address) -> Option<(Address, Option<u32>)> {
        let token: Address = env
            .storage()
            .persistent()
            .get(&DataKey::ContractTokenLatest(contract_id.clone()))?;
        let expiry: Option<u32> = env
            .storage()
            .persistent()
            .get(&DataKey::ContractTokenAllowlist(contract_id, token.clone()))?;
        Some((token, expiry))
    }

    pub fn get_contract_token_entry(env: Env, contract_id: Address, token: Address) -> ContractTokenEntry {
        let key = DataKey::ContractTokenAllowlist(contract_id, token);
        match env.storage().persistent().get::<_, Option<u32>>(&key) {
            None => ContractTokenEntry::Absent,
            Some(None) => ContractTokenEntry::Permanent,
            Some(Some(expiry)) => ContractTokenEntry::Expires(expiry),
        }
    }

    /// Permissionlessly remove a contract-level allowlist entry once its
    /// time-bounded expiry has passed, freeing the stale storage entry.
    /// Mirrors the auto_* maintenance pattern used elsewhere in the codebase
    /// (e.g. auto_release_expired). Permanent entries (None expiry) never
    /// expire and are not eligible for cleanup.
    pub fn cleanup_expired_contract_token(env: Env, contract_id: Address, token: Address) {
        Self::require_not_globally_paused(&env);
        let key = DataKey::ContractTokenAllowlist(contract_id.clone(), token.clone());
        let stored: Option<u32> = env
            .storage().persistent()
            .get(&key)
            .expect("No contract-level allowlist entry");
        let expiry = stored.expect("Entry is permanent and cannot be cleaned up");
        if env.ledger().sequence() < expiry {
            panic!("Entry has not expired yet");
        }
        env.storage().persistent().remove(&key);
        events::emit_contract_token_allowlist_updated(&env, contract_id, token, false, None);
    }

    pub fn is_token_allowed_for_contract(env: Env, contract_id: Address, token: Address) -> bool {
        let key = DataKey::ContractTokenAllowlist(contract_id, token.clone());
        if let Some(expiry) = env.storage().persistent().get::<_, Option<u32>>(&key) {
            match expiry {
                None => return true,
                Some(exp) => {
                    if env.ledger().sequence() < exp {
                        return true;
                    }
                }
            }
        }
        Self::is_token_allowed(env, token)
    }

    pub fn set_token_quota(
        env: Env,
        admin: Address,
        token: Address,
        max_volume_per_period: i128,
        period_ledgers: u32,
        max_per_transaction: Option<i128>,
    ) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        if !env.storage().persistent().has(&DataKey::WhitelistMembership(token.clone())) {
            panic!("Token not whitelisted");
        }
        if env.storage().persistent().has(&DataKey::TokenQuota(token.clone())) {
            panic!("Token already has quota");
        }
        if max_volume_per_period <= 0 { panic!("max_volume_per_period must be positive"); }
        if period_ledgers == 0 { panic!("period_ledgers must be positive"); }
        if period_ledgers > MAX_QUOTA_PERIOD_LEDGERS { panic!("period_ledgers exceeds maximum allowed"); }
        if let Some(max_tx) = max_per_transaction {
            if max_tx <= 0 { panic!("max_per_transaction must be positive"); }
            if max_tx > max_volume_per_period { panic!("max_per_transaction cannot exceed max_volume_per_period"); }
        }
        let quota = TokenQuota { max_volume_per_period, period_ledgers, max_per_transaction };
        env.storage().persistent().set(&DataKey::TokenQuota(token.clone()), &quota);
        env.storage().persistent().extend_ttl(&DataKey::TokenQuota(token.clone()), PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        events::emit_token_quota_set(&env, token, max_volume_per_period, period_ledgers);
    }

    pub fn update_token_quota(
        env: Env,
        admin: Address,
        token: Address,
        max_volume_per_period: i128,
        period_ledgers: u32,
        max_per_transaction: Option<i128>,
    ) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        if max_volume_per_period <= 0 { panic!("max_volume_per_period must be positive"); }
        if period_ledgers == 0 { panic!("period_ledgers must be positive"); }
        if period_ledgers > MAX_QUOTA_PERIOD_LEDGERS { panic!("period_ledgers exceeds maximum allowed"); }
        if !env.storage().persistent().has(&DataKey::TokenQuota(token.clone())) {
            panic!("Token has no quota");
        }
        if let Some(max_tx) = max_per_transaction {
            if max_tx <= 0 { panic!("max_per_transaction must be positive"); }
            if max_tx > max_volume_per_period { panic!("max_per_transaction cannot exceed max_volume_per_period"); }
        }
        let quota = TokenQuota { max_volume_per_period, period_ledgers, max_per_transaction };
        env.storage().persistent().set(&DataKey::TokenQuota(token.clone()), &quota);
        env.storage().persistent().extend_ttl(&DataKey::TokenQuota(token.clone()), PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        events::emit_token_quota_set(&env, token, max_volume_per_period, period_ledgers);
    }

    pub fn remove_token_quota(env: Env, admin: Address, token: Address) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        if !env.storage().persistent().has(&DataKey::TokenQuota(token.clone())) {
            panic!("Token has no quota");
        }
        env.storage().persistent().remove(&DataKey::TokenQuota(token.clone()));
    }

    pub fn get_token_quota(env: Env, token: Address) -> Option<TokenQuota> {
        env.storage().persistent().get(&DataKey::TokenQuota(token))
    }

    pub fn record_token_volume(env: Env, token: Address, amount: i128) -> Result<(), Error> {
        Self::require_not_globally_paused(&env);
        if amount <= 0 { panic!("amount must be positive"); }
        let Some(quota) = env.storage().persistent().get::<_, TokenQuota>(&DataKey::TokenQuota(token.clone())) else {
            return Ok(());
        };
        
        // Check per-transaction limit first
        if let Some(max_tx) = quota.max_per_transaction {
            if amount > max_tx {
                events::emit_token_quota_exceeded(&env, token.clone(), amount, 0);
                return Err(Error::QuotaExceeded);
            }
        }
        
        let current_ledger = env.ledger().sequence();

        let bucket_span = (quota.period_ledgers / VOLUME_AGG_BUCKET_COUNT).max(1);
        let current_bucket_id = current_ledger / bucket_span;
        let current_period_volume = Self::sum_live_volume_buckets(&env, &token, current_bucket_id);
        if current_period_volume + amount > quota.max_volume_per_period {
            events::emit_token_quota_exceeded(&env, token, amount, current_period_volume);
            return Err(Error::QuotaExceeded);
        }

        let slot = current_bucket_id % VOLUME_AGG_BUCKET_COUNT;
        let agg_key = DataKey::TokenVolumeAggBucket(token.clone(), slot);
        let existing: Option<VolumeAggBucket> = env.storage().persistent().get(&agg_key);
        let new_volume = match existing {
            Some(b) if b.bucket_id == current_bucket_id => b.volume + amount,
            _ => amount,
        };
        env.storage().persistent().set(
            &agg_key,
            &VolumeAggBucket { bucket_id: current_bucket_id, volume: new_volume },
        );
        env.storage().persistent().extend_ttl(&agg_key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);

        // Exact per-ledger record retained for `get_token_volume` transparency/audit queries.
        let bucket_key = DataKey::TokenVolumeBucket(token.clone(), current_ledger);
        let mut bucket_volume: i128 = env.storage().persistent().get(&bucket_key).unwrap_or(0);
        bucket_volume += amount;
        env.storage().persistent().set(&bucket_key, &bucket_volume);
        env.storage().persistent().extend_ttl(&bucket_key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        Ok(())
    }

    pub fn get_token_volume(env: Env, token: Address, from_ledger: u32, to_ledger: u32) -> i128 {
        if from_ledger > to_ledger {
            panic!("from_ledger must not exceed to_ledger");
        }
        if to_ledger - from_ledger > MAX_VOLUME_QUERY_RANGE {
            panic!("ledger range exceeds maximum allowed");
        }
        let mut volume: i128 = 0;
        for bucket_ledger in from_ledger..=to_ledger {
            let bucket_volume: i128 = env
                .storage().persistent()
                .get(&DataKey::TokenVolumeBucket(token.clone(), bucket_ledger))
                .unwrap_or(0);
            volume += bucket_volume;
        }
        volume
    }

    /// #540: sum the rolling window from a fixed number of aggregate
    /// buckets instead of iterating every ledger in the period, so cost
    /// stays constant regardless of how large `period_ledgers` is.
    fn sum_live_volume_buckets(env: &Env, token: &Address, current_bucket_id: u32) -> i128 {
        let mut volume: i128 = 0;
        for slot in 0..VOLUME_AGG_BUCKET_COUNT {
            if let Some(bucket) = env
                .storage().persistent()
                .get::<_, VolumeAggBucket>(&DataKey::TokenVolumeAggBucket(token.clone(), slot))
            {
                if current_bucket_id.saturating_sub(bucket.bucket_id) < VOLUME_AGG_BUCKET_COUNT {
                    volume += bucket.volume;
                }
            }
        }
        volume
    }

    /// Current rolling-period volume for `token`, computed from the same
    /// live aggregate buckets `record_token_volume` checks against the
    /// quota. Returns 0 if the token has no quota configured.
    pub fn get_current_period_volume(env: Env, token: Address) -> i128 {
        let Some(quota) = env.storage().persistent().get::<_, TokenQuota>(&DataKey::TokenQuota(token.clone())) else {
            return 0;
        };
        let current_ledger = env.ledger().sequence();
        let bucket_span = (quota.period_ledgers / VOLUME_AGG_BUCKET_COUNT).max(1);
        let current_bucket_id = current_ledger / bucket_span;
        Self::sum_live_volume_buckets(&env, &token, current_bucket_id)
    }

    /// Removes `token` from the whitelist and clears its per-token state.
    /// Shared by `remove_token` and the lazy sunset of deprecated tokens.
    fn delist_token_storage(env: &Env, token: &Address) {
        let membership_key = DataKey::WhitelistMembership(token.clone());
        let whitelist: Vec<Address> = env
            .storage().persistent()
            .get(&DataKey::WhitelistedTokens)
            .unwrap_or_else(|| Vec::new(env));
        let mut new_whitelist = Vec::new(env);
        for existing_token in whitelist.iter() {
            if existing_token != *token {
                new_whitelist.push_back(existing_token);
            }
        }
        env.storage().persistent().set(&DataKey::WhitelistedTokens, &new_whitelist);
        env.storage().persistent().extend_ttl(
            &DataKey::WhitelistedTokens,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        env.storage().persistent().remove(&membership_key);
        if env.storage().persistent().has(&DataKey::SuspensionRecord(token.clone())) {
            env.storage().persistent().remove(&DataKey::SuspensionRecord(token.clone()));
        }
        if env.storage().persistent().has(&DataKey::TokenQuota(token.clone())) {
            env.storage().persistent().remove(&DataKey::TokenQuota(token.clone()));
        }
        if env.storage().persistent().has(&DataKey::TokenTier(token.clone())) {
            env.storage().persistent().remove(&DataKey::TokenTier(token.clone()));
        }
        if env.storage().persistent().has(&DataKey::TokenLimitOverride(token.clone())) {
            env.storage().persistent().remove(&DataKey::TokenLimitOverride(token.clone()));
        }
        if env.storage().persistent().has(&DataKey::TokenMetadata(token.clone())) {
            env.storage().persistent().remove(&DataKey::TokenMetadata(token.clone()));
        }
        if env.storage().persistent().has(&DataKey::TokenDeprecation(token.clone())) {
            env.storage().persistent().remove(&DataKey::TokenDeprecation(token.clone()));
            Self::adjust_deprecated_count(env, false);
        }
        if env.storage().persistent().has(&DataKey::AssetIdentity(token.clone())) {
            env.storage().persistent().remove(&DataKey::AssetIdentity(token.clone()));
        }
        env.storage().persistent().remove(&DataKey2::SacAssetFlags(token.clone()));
        env.storage().persistent().remove(&DataKey2::MaxPriceAge(token.clone()));
        env.storage().persistent().remove(&DataKey2::PriceStale(token.clone()));
        if env.storage().persistent().has(&DataKey2::ListingReview(token.clone())) {
            env.storage().persistent().remove(&DataKey2::ListingReview(token.clone()));
            Self::set_review_index(env, token, None);
        }
    }

    /// Tracks `DeprecatedTokenCount` when it exists (see its doc comment).
    fn adjust_deprecated_count(env: &Env, increment: bool) {
        let maybe: Option<u32> = env.storage().instance().get(&DataKey::DeprecatedTokenCount);
        if let Some(count) = maybe {
            let next = if increment { count + 1 } else { count.saturating_sub(1) };
            env.storage().instance().set(&DataKey::DeprecatedTokenCount, &next);
        }
    }

    /// Lazily applies a passed sunset: if `token` is deprecated and the
    /// current ledger is at or beyond its `sunset_ledger`, the token is
    /// delisted and `TokenSunset` is emitted. Returns `true` if the token
    /// has been sunset (and is therefore no longer whitelisted).
    fn apply_sunset_if_due(env: &Env, token: &Address) -> bool {
        let deprecated_count: Option<u32> =
            env.storage().instance().get(&DataKey::DeprecatedTokenCount);
        if deprecated_count == Some(0) {
            return false;
        }
        let maybe: Option<TokenDeprecation> = env
            .storage().persistent()
            .get(&DataKey::TokenDeprecation(token.clone()));
        let Some(dep) = maybe else {
            return false;
        };
        let current_ledger = env.ledger().sequence();
        if current_ledger < dep.sunset_ledger {
            return false;
        }
        Self::delist_token_storage(env, token);
        Self::log_change(env, token, WhitelistAction::Sunset, &env.current_contract_address());
        events::emit_token_sunset(env, token.clone(), dep.sunset_ledger, current_ledger);
        true
    }

    // ==================== #1300: ORACLE PRICE STALENESS ====================

    /// Set the maximum age, in seconds, of `token`'s canonical-oracle price
    /// (`TokenMetadata::canonical_oracle`). While set, `is_token_usable`
    /// returns `false` whenever that price is older than `max_age_seconds`,
    /// or cannot be read at all. Admin-gated.
    pub fn set_max_price_age(env: Env, admin: Address, token: Address, max_age_seconds: u64) {
        admin.require_auth();
        Self::require_admin(&env, &admin);
        if !env.storage().persistent().has(&DataKey::WhitelistMembership(token.clone())) {
            panic!("Token not whitelisted");
        }
        if max_age_seconds == 0 {
            panic_with_error!(&env, Error::InvalidMaxPriceAge);
        }
        let key = DataKey2::MaxPriceAge(token.clone());
        env.storage().persistent().set(&key, &max_age_seconds);
        env.storage().persistent().extend_ttl(&key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        events::emit_max_price_age_set(&env, token, max_age_seconds);
    }

    /// Stop checking `token`'s oracle price age. Admin-gated.
    pub fn remove_max_price_age(env: Env, admin: Address, token: Address) {
        admin.require_auth();
        Self::require_admin(&env, &admin);
        let key = DataKey2::MaxPriceAge(token.clone());
        if !env.storage().persistent().has(&key) {
            panic!("Max price age not set");
        }
        env.storage().persistent().remove(&key);
        env.storage().persistent().remove(&DataKey2::PriceStale(token.clone()));
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        events::emit_max_price_age_removed(&env, token);
    }

    /// Max oracle price age (seconds) configured for `token`, if any.
    pub fn get_max_price_age(env: Env, token: Address) -> Option<u64> {
        env.storage().persistent().get(&DataKey2::MaxPriceAge(token))
    }

    /// Read-only staleness check: `true` when a max price age is configured
    /// for `token` and its canonical-oracle price is older than that, or
    /// missing. Unlike `is_token_usable` this never writes or emits events.
    pub fn is_price_stale(env: Env, token: Address) -> bool {
        Self::evaluate_price_age(&env, &token)
            .map(|(stale, _, _)| stale)
            .unwrap_or(false)
    }

    /// `None` when no max price age is configured for `token`; otherwise
    /// `(stale, max_age_seconds, price_timestamp)`. A price counts as stale
    /// when the token has no canonical oracle, the oracle call fails or
    /// returns no price or a non-positive price, or the price is older than
    /// the max age. `price_timestamp` is 0 when no price could be read.
    fn evaluate_price_age(env: &Env, token: &Address) -> Option<(bool, u64, u64)> {
        let max_age: u64 = env.storage().persistent().get(&DataKey2::MaxPriceAge(token.clone()))?;
        let oracle_addr: Option<Address> = env
            .storage().persistent()
            .get::<_, TokenMetadata>(&DataKey::TokenMetadata(token.clone()))
            .and_then(|md| md.canonical_oracle);
        let price_timestamp: Option<u64> = oracle_addr.and_then(|addr| {
            match oracle::PriceOracleClient::new(env, &addr)
                .try_lastprice(&OracleAsset::Stellar(token.clone()))
            {
                Ok(Ok(Some(price))) if price.price > 0 => Some(price.timestamp),
                _ => None,
            }
        });
        let stale = match price_timestamp {
            Some(ts) => env.ledger().timestamp().saturating_sub(ts) > max_age,
            None => true,
        };
        Some((stale, max_age, price_timestamp.unwrap_or(0)))
    }

    /// Returns `true` if the token passes the oracle staleness check (or has
    /// none configured). Emits `TokenPriceStale` the first time staleness is
    /// detected, and `TokenPriceFresh` once a fresh price is seen again, so
    /// each staleness episode produces exactly one stale event.
    fn check_price_freshness(env: &Env, token: &Address) -> bool {
        let Some((stale, max_age, price_timestamp)) = Self::evaluate_price_age(env, token) else {
            return true;
        };
        let flag_key = DataKey2::PriceStale(token.clone());
        let flagged = env.storage().persistent().has(&flag_key);
        if stale && !flagged {
            env.storage().persistent().set(&flag_key, &true);
            env.storage().persistent().extend_ttl(&flag_key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
            events::emit_token_price_stale(
                env,
                token.clone(),
                price_timestamp,
                max_age,
                env.ledger().timestamp(),
            );
        } else if !stale && flagged {
            env.storage().persistent().remove(&flag_key);
            events::emit_token_price_fresh(env, token.clone(), price_timestamp);
        }
        !stale
    }

    // ==================== #1302: LISTING REVIEW / EXPIRY ====================

    /// Require `token` to be re-approved every `review_period_ledgers`.
    /// The first call starts the clock at the current ledger; calling it
    /// again changes the period but keeps the last approval ledger.
    /// Admin-gated.
    pub fn set_review_period(env: Env, admin: Address, token: Address, review_period_ledgers: u32) {
        admin.require_auth();
        Self::require_admin(&env, &admin);
        if !env.storage().persistent().has(&DataKey::WhitelistMembership(token.clone())) {
            panic!("Token not whitelisted");
        }
        if review_period_ledgers == 0 {
            panic_with_error!(&env, Error::InvalidReviewPeriod);
        }
        let last_approved_ledger = env
            .storage().persistent()
            .get::<_, ListingReview>(&DataKey2::ListingReview(token.clone()))
            .map(|r| r.last_approved_ledger)
            .unwrap_or_else(|| env.ledger().sequence());
        let review = ListingReview {
            review_period_ledgers,
            last_approved_ledger,
            review_due_ledger: Self::review_due(&env, last_approved_ledger, review_period_ledgers),
        };
        Self::store_listing_review(&env, &token, &review);
        events::emit_review_period_set(&env, token, review_period_ledgers, review.review_due_ledger);
    }

    /// Stop requiring periodic re-approval for `token`. Admin-gated.
    pub fn clear_review_period(env: Env, admin: Address, token: Address) {
        admin.require_auth();
        Self::require_admin(&env, &admin);
        let key = DataKey2::ListingReview(token.clone());
        if !env.storage().persistent().has(&key) {
            panic_with_error!(&env, Error::ReviewPeriodNotSet);
        }
        env.storage().persistent().remove(&key);
        Self::set_review_index(&env, &token, None);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        events::emit_review_period_cleared(&env, token);
    }

    /// Re-approve `token` after review: restarts its review period from the
    /// current ledger and, if the listing had expired, makes it usable for
    /// new positions again. Admin-gated.
    pub fn reapprove_token(env: Env, admin: Address, token: Address) {
        admin.require_auth();
        Self::require_admin(&env, &admin);
        if !env.storage().persistent().has(&DataKey::WhitelistMembership(token.clone())) {
            panic!("Token not whitelisted");
        }
        let mut review: ListingReview = env
            .storage().persistent()
            .get(&DataKey2::ListingReview(token.clone()))
            .unwrap_or_else(|| panic_with_error!(&env, Error::ReviewPeriodNotSet));
        let now = env.ledger().sequence();
        review.last_approved_ledger = now;
        review.review_due_ledger = Self::review_due(&env, now, review.review_period_ledgers);
        Self::store_listing_review(&env, &token, &review);
        Self::log_change(&env, &token, WhitelistAction::Reapproved, &admin);
        events::emit_token_reapproved(&env, token, admin, review.review_due_ledger);
    }

    /// Re-approval schedule for `token`, if one is configured.
    pub fn get_listing_review(env: Env, token: Address) -> Option<ListingReview> {
        env.storage().persistent().get(&DataKey2::ListingReview(token))
    }

    /// `true` when `token` has a review period and its review is overdue.
    pub fn is_listing_expired(env: Env, token: Address) -> bool {
        Self::listing_expired(&env, &token)
    }

    /// Tokens whose review is due at or before `current ledger +
    /// within_ledgers` (pass 0 for tokens already expired). Paginated over
    /// the matching tokens, in address order; `limit` is capped at 50.
    pub fn get_tokens_due_for_review(
        env: Env,
        within_ledgers: u32,
        offset: u32,
        limit: u32,
    ) -> Vec<Address> {
        let index: Map<Address, u32> = env
            .storage().persistent()
            .get(&DataKey2::ReviewDueIndex)
            .unwrap_or_else(|| Map::new(&env));
        let horizon = env.ledger().sequence().saturating_add(within_ledgers);
        let limit = limit.min(MAX_VIEW_PAGE_SIZE);
        let mut skipped = 0u32;
        let mut page = Vec::new(&env);
        for (token, due) in index.iter() {
            if page.len() >= limit {
                break;
            }
            if due > horizon {
                continue;
            }
            if skipped < offset {
                skipped += 1;
                continue;
            }
            page.push_back(token);
        }
        page
    }

    fn listing_expired(env: &Env, token: &Address) -> bool {
        env.storage()
            .persistent()
            .get::<_, ListingReview>(&DataKey2::ListingReview(token.clone()))
            .map(|r| env.ledger().sequence() >= r.review_due_ledger)
            .unwrap_or(false)
    }

    fn review_due(env: &Env, from_ledger: u32, period: u32) -> u32 {
        from_ledger
            .checked_add(period)
            .unwrap_or_else(|| panic_with_error!(env, Error::InvalidReviewPeriod))
    }

    fn store_listing_review(env: &Env, token: &Address, review: &ListingReview) {
        let key = DataKey2::ListingReview(token.clone());
        env.storage().persistent().set(&key, review);
        env.storage().persistent().extend_ttl(&key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        Self::set_review_index(env, token, Some(review.review_due_ledger));
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Sets (`Some(due)`) or removes (`None`) `token` in `ReviewDueIndex`.
    fn set_review_index(env: &Env, token: &Address, due: Option<u32>) {
        let mut index: Map<Address, u32> = env
            .storage().persistent()
            .get(&DataKey2::ReviewDueIndex)
            .unwrap_or_else(|| Map::new(env));
        match due {
            Some(d) => index.set(token.clone(), d),
            None => {
                if index.remove(token.clone()).is_none() {
                    return;
                }
            }
        }
        env.storage().persistent().set(&DataKey2::ReviewDueIndex, &index);
        env.storage().persistent().extend_ttl(
            &DataKey2::ReviewDueIndex,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
    }

    // ==================== #1303: WHITELIST CHANGE LOG ====================

    /// A page of the whitelist change log, oldest first, starting at entry
    /// `start`. `limit` is capped at 50; an empty page means `start` is past
    /// the end (see `get_change_log_count`).
    pub fn get_change_log(env: Env, start: u32, limit: u32) -> Vec<WhitelistChange> {
        let count = Self::get_change_log_count(env.clone());
        let start = start.min(count);
        let end = start + limit.min(MAX_VIEW_PAGE_SIZE).min(count - start);
        let mut page = Vec::new(&env);
        for id in start..end {
            if let Some(entry) = env
                .storage().persistent()
                .get::<_, WhitelistChange>(&DataKey2::ChangeLogEntry(id))
            {
                page.push_back(entry);
            }
        }
        page
    }

    /// Total number of entries ever written to the change log.
    pub fn get_change_log_count(env: Env) -> u32 {
        env.storage().instance().get(&DataKey2::ChangeLogCount).unwrap_or(0)
    }

    fn log_change(env: &Env, token: &Address, action: WhitelistAction, actor: &Address) {
        let id: u32 = env.storage().instance().get(&DataKey2::ChangeLogCount).unwrap_or(0);
        let entry = WhitelistChange {
            id,
            token: token.clone(),
            action,
            actor: actor.clone(),
            ledger: env.ledger().sequence(),
        };
        let key = DataKey2::ChangeLogEntry(id);
        env.storage().persistent().set(&key, &entry);
        env.storage().persistent().extend_ttl(&key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        env.storage().instance().set(&DataKey2::ChangeLogCount, &(id + 1));
    }

    // ==================== #1182: M-OF-N MULTISIG ADMIN ====================

    /// One-time setup of an M-of-N signer set. Once set, `add_token`,
    /// `batch_add_tokens`, `remove_token`, `schedule_token_removal` and
    /// `assign_token_tier` are disabled for the single admin key; those
    /// changes must go through `propose_whitelist_change` /
    /// `approve_whitelist_change`. The guardian keeps its suspend-only power
    /// and may not be a signer.
    pub fn init_multisig(env: Env, admin: Address, signers: Vec<Address>, threshold: u32) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        if env.storage().instance().has(&DataKey::MultisigConfig) {
            panic!("MultisigAlreadyInitialized");
        }
        if signers.is_empty() {
            panic!("MultisigSignersEmpty");
        }
        if signers.len() > MAX_MULTISIG_SIGNERS {
            panic!("TooManyMultisigSigners");
        }
        if threshold == 0 || threshold > signers.len() {
            panic!("InvalidMultisigThreshold");
        }
        let guardian: Option<Address> = env.storage().instance().get(&DataKey::Guardian);
        for i in 0..signers.len() {
            let a = signers.get(i).unwrap();
            if guardian.as_ref() == Some(&a) {
                panic!("GuardianCannotBeMultisigSigner");
            }
            for j in (i + 1)..signers.len() {
                if signers.get(j).unwrap() == a {
                    panic!("DuplicateMultisigSigner");
                }
            }
        }
        let config = MultisigConfig { signers: signers.clone(), threshold };
        env.storage().instance().set(&DataKey::MultisigConfig, &config);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        events::emit_multisig_initialized(&env, signers, threshold);
    }

    pub fn get_multisig_config(env: Env) -> Option<MultisigConfig> {
        env.storage().instance().get(&DataKey::MultisigConfig)
    }

    /// A signer proposes a listing, removal or tier change. The proposer's
    /// approval is counted immediately; the change executes as soon as
    /// `threshold` distinct signers have approved.
    pub fn propose_whitelist_change(env: Env, signer: Address, action: MultisigAction) -> u32 {
        Self::require_not_globally_paused(&env);
        signer.require_auth();
        Self::require_multisig_signer(&env, &signer);
        let id: u32 = env
            .storage().instance()
            .get(&DataKey::MultisigProposalCounter)
            .unwrap_or(0u32)
            + 1;
        env.storage().instance().set(&DataKey::MultisigProposalCounter, &id);
        let mut approvals = Vec::new(&env);
        approvals.push_back(signer.clone());
        let proposal = MultisigProposal {
            id,
            proposer: signer.clone(),
            action,
            approvals,
            executed: false,
            created_ledger: env.ledger().sequence(),
        };
        events::emit_multisig_change_proposed(&env, id, signer);
        Self::store_or_execute_proposal(&env, proposal);
        id
    }

    /// A signer approves a pending proposal; executes once threshold is met.
    pub fn approve_whitelist_change(env: Env, signer: Address, proposal_id: u32) {
        Self::require_not_globally_paused(&env);
        signer.require_auth();
        Self::require_multisig_signer(&env, &signer);
        let mut proposal: MultisigProposal = env
            .storage().persistent()
            .get(&DataKey::MultisigProposal(proposal_id))
            .unwrap_or_else(|| panic!("MultisigProposalNotFound"));
        if proposal.executed {
            panic!("MultisigProposalAlreadyExecuted");
        }
        if proposal.approvals.contains(&signer) {
            panic!("MultisigAlreadyApproved");
        }
        proposal.approvals.push_back(signer.clone());
        events::emit_multisig_change_approved(&env, proposal_id, signer);
        Self::store_or_execute_proposal(&env, proposal);
    }

    pub fn get_multisig_proposal(env: Env, proposal_id: u32) -> Option<MultisigProposal> {
        env.storage().persistent().get(&DataKey::MultisigProposal(proposal_id))
    }

    fn store_or_execute_proposal(env: &Env, mut proposal: MultisigProposal) {
        let config: MultisigConfig = env
            .storage().instance()
            .get(&DataKey::MultisigConfig)
            .unwrap_or_else(|| panic!("MultisigNotInitialized"));
        if proposal.approvals.len() >= config.threshold {
            let executor = env.current_contract_address();
            match proposal.action.clone() {
                MultisigAction::AddToken(token) => Self::do_add_token(env, token, executor),
                MultisigAction::RemoveToken(token) => Self::do_remove_token(env, token, executor),
                MultisigAction::AssignTier(token, tier_id) => {
                    Self::do_assign_tier(env, token, tier_id, executor)
                }
            }
            proposal.executed = true;
            events::emit_multisig_change_executed(env, proposal.id);
        }
        let key = DataKey::MultisigProposal(proposal.id);
        env.storage().persistent().set(&key, &proposal);
        env.storage().persistent().extend_ttl(&key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    fn require_no_multisig(env: &Env) {
        if env.storage().instance().has(&DataKey::MultisigConfig) {
            panic!("MultisigRequired");
        }
    }

    fn is_multisig_signer(env: &Env, who: &Address) -> bool {
        env.storage()
            .instance()
            .get::<_, MultisigConfig>(&DataKey::MultisigConfig)
            .map(|c| c.signers.contains(who))
            .unwrap_or(false)
    }

    fn require_multisig_signer(env: &Env, who: &Address) {
        if !env.storage().instance().has(&DataKey::MultisigConfig) {
            panic!("MultisigNotInitialized");
        }
        if !Self::is_multisig_signer(env, who) {
            panic!("NotMultisigSigner");
        }
    }

    // ==================== #1183: SWAP PAIR ALLOWLIST ====================

    /// Allow swaps between whitelisted tokens `a` and `b` (order-independent)
    /// with at most `max_slippage_bps` slippage. Admin-gated; re-calling
    /// updates the slippage cap.
    pub fn allow_swap_pair(env: Env, admin: Address, a: Address, b: Address, max_slippage_bps: u32) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        if a == b {
            panic!("SwapPairTokensIdentical");
        }
        if max_slippage_bps > 10_000 {
            panic!("InvalidMaxSlippageBps");
        }
        if !env.storage().persistent().has(&DataKey::WhitelistMembership(a.clone()))
            || !env.storage().persistent().has(&DataKey::WhitelistMembership(b.clone()))
        {
            panic!("Token not whitelisted");
        }
        let key = Self::swap_pair_key(&a, &b);
        env.storage().persistent().set(&key, &max_slippage_bps);
        env.storage().persistent().extend_ttl(&key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        events::emit_swap_pair_allowed(&env, a, b, max_slippage_bps);
    }

    /// Remove a pair from the swap allowlist. Admin-gated.
    pub fn disallow_swap_pair(env: Env, admin: Address, a: Address, b: Address) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        let key = Self::swap_pair_key(&a, &b);
        if !env.storage().persistent().has(&key) {
            panic!("SwapPairNotAllowed");
        }
        env.storage().persistent().remove(&key);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        events::emit_swap_pair_disallowed(&env, a, b);
    }

    /// True when the pair is allowlisted and both tokens are currently allowed
    /// (whitelisted, not suspended, not past sunset). Order-independent.
    pub fn is_swap_pair_allowed(env: Env, a: Address, b: Address) -> bool {
        if a == b || !env.storage().persistent().has(&Self::swap_pair_key(&a, &b)) {
            return false;
        }
        Self::is_token_allowed(env.clone(), a) && Self::is_token_allowed(env, b)
    }

    /// Max slippage configured for the pair, or `None` if not allowlisted.
    pub fn get_swap_pair_max_slippage(env: Env, a: Address, b: Address) -> Option<u32> {
        env.storage().persistent().get(&Self::swap_pair_key(&a, &b))
    }

    fn swap_pair_key(a: &Address, b: &Address) -> DataKey {
        if a < b {
            DataKey::SwapPair(a.clone(), b.clone())
        } else {
            DataKey::SwapPair(b.clone(), a.clone())
        }
    }

    // ==================== PAUSE REGISTRY (#1298) ====================

    /// Admin: set (or clear with `None`) the protocol-wide `ahjoor-pause-registry`.
    /// While the registry reports a global pause, every state-changing function
    /// fails with `ProtocolPaused`; read-only checks keep working. This setter is
    /// deliberately exempt so the admin can detach a misbehaving registry.
    pub fn set_pause_registry(env: Env, admin: Address, registry: Option<Address>) {
        admin.require_auth();
        Self::require_admin(&env, &admin);
        match registry {
            Some(r) => env.storage().instance().set(&DataKey::PauseRegistry, &r),
            None => env.storage().instance().remove(&DataKey::PauseRegistry),
        }
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    pub fn get_pause_registry(env: Env) -> Option<Address> {
        env.storage().instance().get(&DataKey::PauseRegistry)
    }

    /// `true` while the configured pause registry reports a global pause.
    pub fn is_globally_paused(env: Env) -> bool {
        ahjoor_common::pause_registry::is_globally_paused(
            &env,
            env.storage().instance().get(&DataKey::PauseRegistry),
        )
    }

    fn require_not_globally_paused(env: &Env) {
        if Self::is_globally_paused(env.clone()) {
            panic_with_error!(env, Error::ProtocolPaused);
        }
    }

    fn require_admin(env: &Env, caller: &Address) {
        let admin: Address = env
            .storage().instance()
            .get(&DataKey::Admin)
            .expect("Contract not initialized");
        if caller != &admin {
            panic!("Unauthorized: caller is not admin");
        }
    }

    pub fn set_governance_token(env: Env, admin: Address, governance_token: Address) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        env.storage().instance().set(&DataKey::GovernanceToken, &governance_token);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    pub fn set_min_proposal_stake(env: Env, admin: Address, min_stake: i128) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        if min_stake <= 0 { panic!("min_stake must be positive"); }
        env.storage().instance().set(&DataKey::MinProposalStake, &min_stake);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    pub fn set_voting_window_ledgers(env: Env, admin: Address, ledgers: u32) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        if ledgers == 0 { panic!("ledgers must be positive"); }
        env.storage().instance().set(&DataKey::VotingWindowLedgers, &ledgers);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    pub fn set_enactment_delay_ledgers(env: Env, admin: Address, ledgers: u32) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        if ledgers == 0 { panic!("ledgers must be positive"); }
        env.storage().instance().set(&DataKey::EnactmentDelayLedgers, &ledgers);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Returns the minimum governance-token balance required to propose a listing.
    /// Defaults to `DEFAULT_MIN_PROPOSAL_STAKE` (1) if `set_min_proposal_stake` was never called.
    pub fn get_min_proposal_stake(env: Env) -> i128 {
        env.storage()
            .instance()
            .get(&DataKey::MinProposalStake)
            .unwrap_or(DEFAULT_MIN_PROPOSAL_STAKE)
    }

    /// Returns the delay (in ledgers) between a proposal passing and its enactment deadline.
    /// Defaults to `DEFAULT_ENACTMENT_DELAY_LEDGERS` (34_560) if `set_enactment_delay_ledgers`
    /// was never called.
    pub fn get_enactment_delay_ledgers(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::EnactmentDelayLedgers)
            .unwrap_or(DEFAULT_ENACTMENT_DELAY_LEDGERS)
    }

    pub fn set_quorum_bps(env: Env, admin: Address, quorum_bps: u32) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        if quorum_bps > 10_000 { panic!("quorum_bps cannot exceed 10000"); }
        env.storage().instance().set(&DataKey::QuorumBps, &quorum_bps);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Returns the current governance configuration as
    /// `(governance_token, min_stake, voting_window_ledgers, enactment_delay_ledgers, quorum_bps)`.
    ///
    /// Unset scalar values fall back to the same defaults used by proposal/voting
    /// flows. `governance_token` is `None` until `set_governance_token` is called.
    pub fn get_governance_config(env: Env) -> (Option<Address>, i128, u32, u32, u32) {
        let governance_token: Option<Address> = env
            .storage()
            .instance()
            .get(&DataKey::GovernanceToken);
        let min_stake: i128 = env
            .storage()
            .instance()
            .get(&DataKey::MinProposalStake)
            .unwrap_or(1);
        let voting_window_ledgers: u32 = env
            .storage()
            .instance()
            .get(&DataKey::VotingWindowLedgers)
            .unwrap_or(DEFAULT_VOTING_WINDOW_LEDGERS);
        let enactment_delay_ledgers: u32 = env
            .storage()
            .instance()
            .get(&DataKey::EnactmentDelayLedgers)
            .unwrap_or(DEFAULT_ENACTMENT_DELAY_LEDGERS);
        let quorum_bps: u32 = env
            .storage()
            .instance()
            .get(&DataKey::QuorumBps)
            .unwrap_or(DEFAULT_QUORUM_BPS);
        (
            governance_token,
            min_stake,
            voting_window_ledgers,
            enactment_delay_ledgers,
            quorum_bps,
        )
    }

    pub fn propose_token_listing(env: Env, proposer: Address, token: Address, rationale_hash: BytesN<32>) -> u32 {
        Self::require_not_globally_paused(&env);
        proposer.require_auth();
        let governance_token: Address = env
            .storage().instance()
            .get(&DataKey::GovernanceToken)
            .expect("GovernanceTokenNotConfigured");
        let is_curator = env.storage().persistent().has(&DataKey::Curator(proposer.clone()));
        if is_curator {
            let open = Self::get_curator_open_proposals(env.clone(), proposer.clone());
            if open >= Self::get_curator_max_open_proposals(env.clone()) {
                panic_with_error!(&env, Error::CuratorProposalLimitReached);
            }
        } else {
            let min_stake: i128 = env
                .storage().instance()
                .get(&DataKey::MinProposalStake)
                .unwrap_or(1);
            let proposer_balance = token::Client::new(&env, &governance_token).balance(&proposer);
            if proposer_balance < min_stake {
                panic!("InsufficientProposerStake");
            }
        }
        // #1299: collect the non-refundable application fee, if configured.
        let fee_paid: Option<ListingFeeConfig> = Self::get_listing_fee(env.clone())
            .filter(|fee| !(is_curator && fee.curators_exempt));
        if let Some(fee) = &fee_paid {
            token::Client::new(&env, &fee.token).transfer(&proposer, &fee.treasury, &fee.amount);
        }
        let voting_window: u32 = env
            .storage().instance()
            .get(&DataKey::VotingWindowLedgers)
            .unwrap_or(DEFAULT_VOTING_WINDOW_LEDGERS);
        let proposal_id: u32 = env
            .storage().instance()
            .get(&DataKey::ProposalCounter)
            .unwrap_or(0);
        let proposal = ListingProposal {
            proposal_id,
            token: token.clone(),
            proposer: proposer.clone(),
            rationale_hash,
            voting_deadline_ledger: env.ledger().sequence() + voting_window,
            approve_weight: 0,
            reject_weight: 0,
            status: ProposalStatus::Active,
            enactment_deadline_ledger: 0,
        };
        env.storage().persistent().set(&DataKey::ListingProposal(proposal_id), &proposal);
        env.storage().persistent().extend_ttl(&DataKey::ListingProposal(proposal_id), PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        env.storage().instance().set(&DataKey::ProposalCounter, &(proposal_id + 1));
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        if is_curator {
            let open = Self::get_curator_open_proposals(env.clone(), proposer.clone());
            let count_key = DataKey::CuratorOpenProposals(proposer.clone());
            env.storage().persistent().set(&count_key, &(open + 1));
            env.storage().persistent().extend_ttl(&count_key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
            let sponsor_key = DataKey::CuratorProposal(proposal_id);
            env.storage().persistent().set(&sponsor_key, &proposer);
            env.storage().persistent().extend_ttl(&sponsor_key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        }
        if let Some(fee) = fee_paid {
            listing_fee::ListingFeeCollected {
                proposal_id,
                proposer: proposer.clone(),
                token: fee.token,
                amount: fee.amount,
                treasury: fee.treasury,
            }
            .publish(&env);
        }
        events::emit_listing_proposed(&env, proposal_id, token, proposer);
        proposal_id
    }

    // ==================== LISTING APPLICATION FEE (#1299) ====================

    /// Admin: charge `amount` of `fee_token` to open a listing proposal,
    /// forwarded to `treasury`. With `curators_exempt`, curators propose
    /// without paying. Replaces any previous fee; applies to proposals
    /// created afterwards.
    pub fn set_listing_fee(
        env: Env,
        admin: Address,
        fee_token: Address,
        amount: i128,
        treasury: Address,
        curators_exempt: bool,
    ) {
        admin.require_auth();
        Self::require_admin(&env, &admin);
        if amount <= 0 || treasury == env.current_contract_address() {
            panic_with_error!(&env, Error::InvalidListingFee);
        }
        let config = ListingFeeConfig {
            token: fee_token.clone(),
            amount,
            treasury: treasury.clone(),
            curators_exempt,
        };
        env.storage().instance().set(&ListingFeeKey::ListingFeeConfig, &config);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        listing_fee::ListingFeeSet {
            token: fee_token,
            amount,
            treasury,
            curators_exempt,
        }
        .publish(&env);
    }

    /// Admin: stop charging a listing fee.
    pub fn clear_listing_fee(env: Env, admin: Address) {
        admin.require_auth();
        Self::require_admin(&env, &admin);
        env.storage().instance().remove(&ListingFeeKey::ListingFeeConfig);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        listing_fee::ListingFeeCleared { admin }.publish(&env);
    }

    /// The listing fee configuration, or `None` when no fee is charged.
    pub fn get_listing_fee(env: Env) -> Option<ListingFeeConfig> {
        env.storage().instance().get(&ListingFeeKey::ListingFeeConfig)
    }

    pub fn vote_listing(env: Env, voter: Address, proposal_id: u32, approve: bool, weight: i128) {
        Self::require_not_globally_paused(&env);
        voter.require_auth();
        if weight <= 0 { panic!("weight must be positive"); }
        let snapshot_key = DataKey::VoteWeightSnapshot(proposal_id, voter.clone());
        let snapshot_balance: i128 = match env.storage().persistent().get(&snapshot_key) {
            Some(balance) => balance,
            None => {
                let governance_token: Address = env
                    .storage().instance()
                    .get(&DataKey::GovernanceToken)
                    .expect("GovernanceTokenNotConfigured");
                let balance = token::Client::new(&env, &governance_token).balance(&voter);
                env.storage().persistent().set(&snapshot_key, &balance);
                env.storage().persistent().extend_ttl(&snapshot_key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
                balance
            }
        };
        if weight > snapshot_balance { panic!("VoteWeightExceedsBalance"); }
        let mut proposal: ListingProposal = env
            .storage().persistent()
            .get(&DataKey::ListingProposal(proposal_id))
            .expect("ProposalNotFound");
        if proposal.status != ProposalStatus::Active { panic!("ProposalNotActive"); }
        if env.ledger().sequence() > proposal.voting_deadline_ledger { panic!("VotingWindowClosed"); }
        let vote_key = DataKey::VoteRecord(proposal_id, voter.clone());
        if let Some((prev_approve, prev_weight)) = env
            .storage().persistent()
            .get::<DataKey, (bool, i128)>(&vote_key)
        {
            if prev_approve {
                proposal.approve_weight = proposal.approve_weight.saturating_sub(prev_weight);
            } else {
                proposal.reject_weight = proposal.reject_weight.saturating_sub(prev_weight);
            }
        }
        if approve {
            proposal.approve_weight = proposal.approve_weight.saturating_add(weight);
        } else {
            proposal.reject_weight = proposal.reject_weight.saturating_add(weight);
        }
        env.storage().persistent().set(&vote_key, &(approve, weight));
        env.storage().persistent().extend_ttl(&vote_key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        env.storage().persistent().set(&DataKey::ListingProposal(proposal_id), &proposal);
        env.storage().persistent().extend_ttl(&DataKey::ListingProposal(proposal_id), PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        events::emit_listing_vote_cast(&env, proposal_id, voter, approve, weight);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    pub fn finalise_listing_proposal(env: Env, proposal_id: u32) {
        Self::require_not_globally_paused(&env);
        let mut proposal: ListingProposal = env
            .storage().persistent()
            .get(&DataKey::ListingProposal(proposal_id))
            .expect("ProposalNotFound");
        if proposal.status != ProposalStatus::Active { panic!("ProposalNotActive"); }
        if env.ledger().sequence() <= proposal.voting_deadline_ledger { panic!("VotingWindowNotClosed"); }
        let total_weight = proposal.approve_weight + proposal.reject_weight;
        let quorum_bps: u32 = env
            .storage().instance()
            .get(&DataKey::QuorumBps)
            .unwrap_or(DEFAULT_QUORUM_BPS);
        let quorum_met = if total_weight > 0 {
            proposal.approve_weight * 10_000 >= quorum_bps as i128 * total_weight
        } else {
            false
        };
        if quorum_met {
            let enactment_delay: u32 = env
                .storage().instance()
                .get(&DataKey::EnactmentDelayLedgers)
                .unwrap_or(DEFAULT_ENACTMENT_DELAY_LEDGERS);
            proposal.status = ProposalStatus::PendingEnactment;
            proposal.enactment_deadline_ledger = env.ledger().sequence() + enactment_delay;
        } else {
            proposal.status = ProposalStatus::Failed;
            Self::release_curator_slot(&env, proposal_id);
        }
        env.storage().persistent().set(&DataKey::ListingProposal(proposal_id), &proposal);
        env.storage().persistent().extend_ttl(&DataKey::ListingProposal(proposal_id), PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    pub fn enact_listing(env: Env, proposal_id: u32) {
        Self::require_not_globally_paused(&env);
        let mut proposal: ListingProposal = env
            .storage().persistent()
            .get(&DataKey::ListingProposal(proposal_id))
            .expect("ProposalNotFound");
        if proposal.status != ProposalStatus::PendingEnactment { panic!("ProposalNotPendingEnactment"); }
        if env.ledger().sequence() <= proposal.enactment_deadline_ledger { panic!("EnactmentDelayNotElapsed"); }
        let membership_key = DataKey::WhitelistMembership(proposal.token.clone());
        if !env.storage().persistent().has(&membership_key) {
            let mut whitelist: Vec<Address> = env
                .storage().persistent()
                .get(&DataKey::WhitelistedTokens)
                .unwrap_or_else(|| Vec::new(&env));
            whitelist.push_back(proposal.token.clone());
            env.storage().persistent().set(&DataKey::WhitelistedTokens, &whitelist);
            env.storage().persistent().extend_ttl(&DataKey::WhitelistedTokens, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
            env.storage().persistent().set(&membership_key, &true);
            env.storage().persistent().extend_ttl(&membership_key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
            Self::log_change(&env, &proposal.token, WhitelistAction::Added, &env.current_contract_address());
        }
        proposal.status = ProposalStatus::Enacted;
        Self::release_curator_slot(&env, proposal_id);
        env.storage().persistent().set(&DataKey::ListingProposal(proposal_id), &proposal);
        env.storage().persistent().extend_ttl(&DataKey::ListingProposal(proposal_id), PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        events::emit_listing_enacted(&env, proposal_id, proposal.token);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    pub fn veto_listing_proposal(env: Env, admin: Address, proposal_id: u32, reason_hash: BytesN<32>) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        let mut proposal: ListingProposal = env
            .storage().persistent()
            .get(&DataKey::ListingProposal(proposal_id))
            .expect("ProposalNotFound");
        if proposal.status == ProposalStatus::Enacted || proposal.status == ProposalStatus::Vetoed {
            panic!("ProposalAlreadyTerminal");
        }
        proposal.status = ProposalStatus::Vetoed;
        Self::release_curator_slot(&env, proposal_id);
        env.storage().persistent().set(&DataKey::ListingProposal(proposal_id), &proposal);
        env.storage().persistent().extend_ttl(&DataKey::ListingProposal(proposal_id), PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        events::emit_listing_vetoed(&env, proposal_id, reason_hash);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    pub fn get_listing_proposal(env: Env, proposal_id: u32) -> ListingProposal {
        env.storage().persistent()
            .get(&DataKey::ListingProposal(proposal_id))
            .expect("ProposalNotFound")
    }

    pub fn get_proposal_counter(env: Env) -> u32 {
        env.storage().instance().get(&DataKey::ProposalCounter).unwrap_or(0)
    }

    /// Returns `Some(true)` if the voter approved, `Some(false)` if they
    /// rejected, or `None` if they have not voted on this proposal.
    pub fn get_vote_record(env: Env, proposal_id: u32, voter: Address) -> Option<bool> {
        env.storage().persistent().get::<DataKey, (bool, i128)>(&DataKey::VoteRecord(proposal_id, voter)).map(|(approve, _)| approve)
    }

    /// Returns the governance-token balance snapshotted the first time
    /// `voter` voted on `proposal_id`, or `None` if they have not voted yet.
    /// This balance stays fixed for the life of the proposal even if the
    /// voter's live token balance later changes.
    pub fn get_vote_weight_snapshot(env: Env, proposal_id: u32, voter: Address) -> Option<i128> {
        env.storage().persistent().get(&DataKey::VoteWeightSnapshot(proposal_id, voter))
    }

    // ==================== GOVERNANCE CURATORS ====================

    /// Register `curator` as a trusted reviewer. Curator listing proposals
    /// skip `MinProposalStake` but still go through voting, finalisation and
    /// enactment like any other proposal. Admin-gated.
    pub fn add_curator(env: Env, admin: Address, curator: Address) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        let key = DataKey::Curator(curator.clone());
        if env.storage().persistent().has(&key) {
            panic_with_error!(&env, Error::CuratorAlreadyExists);
        }
        env.storage().persistent().set(&key, &true);
        env.storage().persistent().extend_ttl(&key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
        events::emit_curator_added(&env, curator, admin);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Remove `curator`. Their already-open proposals keep running through
    /// voting; new proposals from them need the normal stake. Admin-gated.
    pub fn remove_curator(env: Env, admin: Address, curator: Address) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        let key = DataKey::Curator(curator.clone());
        if !env.storage().persistent().has(&key) {
            panic_with_error!(&env, Error::CuratorNotFound);
        }
        env.storage().persistent().remove(&key);
        events::emit_curator_removed(&env, curator, admin);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    pub fn is_curator(env: Env, curator: Address) -> bool {
        env.storage().persistent().has(&DataKey::Curator(curator))
    }

    /// Set how many stake-free proposals a curator may have open at once.
    /// Admin-gated; `max` must be at least 1.
    pub fn set_curator_max_open_proposals(env: Env, admin: Address, max: u32) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        if max == 0 {
            panic_with_error!(&env, Error::InvalidCuratorLimit);
        }
        env.storage().instance().set(&DataKey::CuratorMaxOpenProposals, &max);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Defaults to `DEFAULT_CURATOR_MAX_OPEN_PROPOSALS` (3).
    pub fn get_curator_max_open_proposals(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::CuratorMaxOpenProposals)
            .unwrap_or(DEFAULT_CURATOR_MAX_OPEN_PROPOSALS)
    }

    /// Number of the curator's stake-free proposals still `Active` or
    /// `PendingEnactment`.
    pub fn get_curator_open_proposals(env: Env, curator: Address) -> u32 {
        env.storage()
            .persistent()
            .get(&DataKey::CuratorOpenProposals(curator))
            .unwrap_or(0)
    }

    /// Frees the sponsoring curator's open-proposal slot once a proposal
    /// reaches a terminal status. No-op for stake-backed proposals and for
    /// proposals whose slot was already released.
    fn release_curator_slot(env: &Env, proposal_id: u32) {
        let sponsor_key = DataKey::CuratorProposal(proposal_id);
        let curator: Option<Address> = env.storage().persistent().get(&sponsor_key);
        if let Some(curator) = curator {
            env.storage().persistent().remove(&sponsor_key);
            let count_key = DataKey::CuratorOpenProposals(curator);
            let open: u32 = env.storage().persistent().get(&count_key).unwrap_or(0);
            if open <= 1 {
                env.storage().persistent().remove(&count_key);
            } else {
                env.storage().persistent().set(&count_key, &(open - 1));
                env.storage().persistent().extend_ttl(&count_key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
            }
        }
    }

    // ==================== TIMELOCKED TOKEN REMOVAL ====================

    /// Schedule a token removal with a timelock. The token will be eligible for
    /// removal after `removal_delay_ledgers` have passed. During this period,
    /// the removal can be cancelled. Admin-gated.
    pub fn schedule_token_removal(
        env: Env,
        admin: Address,
        token: Address,
        removal_delay_ledgers: u32,
        reason_hash: BytesN<32>,
    ) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        Self::require_no_multisig(&env);
        
        if !env.storage().persistent().has(&DataKey::WhitelistMembership(token.clone())) {
            panic!("Token not whitelisted");
        }
        
        let removal_key = DataKey::TokenRemovalRequest(token.clone());
        if env.storage().persistent().has(&removal_key) {
            panic!("Removal already scheduled");
        }
        
        let current_ledger = env.ledger().sequence();
        let removal_ledger = current_ledger + removal_delay_ledgers;
        
        let removal_request = TokenRemovalRequest {
            token: token.clone(),
            scheduled_at_ledger: current_ledger,
            removal_ledger,
            requester: admin.clone(),
            reason_hash: reason_hash.clone(),
        };
        
        env.storage().persistent().set(&removal_key, &removal_request);
        env.storage().persistent().extend_ttl(
            &removal_key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        
        events::emit_token_removal_scheduled(&env, token, admin, removal_ledger, reason_hash);
    }

    /// Cancel a scheduled token removal before it becomes active. Admin-gated.
    pub fn cancel_token_removal(env: Env, admin: Address, token: Address) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        
        let removal_key = DataKey::TokenRemovalRequest(token.clone());
        let removal_request: TokenRemovalRequest = env
            .storage().persistent()
            .get(&removal_key)
            .expect("Removal not scheduled");
        
        let current_ledger = env.ledger().sequence();
        if current_ledger >= removal_request.removal_ledger {
            panic!("Removal already active, cannot cancel");
        }
        
        env.storage().persistent().remove(&removal_key);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        
        events::emit_token_removal_cancelled(&env, token, admin);
    }

    /// Execute a scheduled token removal once the timelock has expired.
    /// Permissionless: anyone can call this after the removal_ledger is reached.
    pub fn execute_token_removal(env: Env, token: Address) {
        Self::require_not_globally_paused(&env);
        let removal_key = DataKey::TokenRemovalRequest(token.clone());
        let removal_request: TokenRemovalRequest = env
            .storage().persistent()
            .get(&removal_key)
            .expect("Removal not scheduled");
        
        let current_ledger = env.ledger().sequence();
        if current_ledger < removal_request.removal_ledger {
            panic!("Removal not yet active");
        }
        
        // Remove the token
        Self::delist_token_storage(&env, &token);
        
        Self::log_change(&env, &token, WhitelistAction::Removed, &removal_request.requester);

        // Remove the removal request
        env.storage().persistent().remove(&removal_key);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        
        events::emit_token_removed_via_timelock(&env, token, removal_request.requester);
    }

    /// Get the scheduled removal request for a token, if any.
    pub fn get_token_removal_request(env: Env, token: Address) -> Option<TokenRemovalRequest> {
        env.storage().persistent().get(&DataKey::TokenRemovalRequest(token))
    }

    // ==================== TOKEN CATEGORY TAGS ====================

    /// Assign a category to a whitelisted token for filtering and organization. Admin-gated.
    pub fn assign_token_category(
        env: Env,
        admin: Address,
        token: Address,
        category: TokenCategory,
    ) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        
        if !env.storage().persistent().has(&DataKey::WhitelistMembership(token.clone())) {
            panic!("Token not whitelisted");
        }
        
        // Get old category if exists
        let old_category: Option<TokenCategory> = env
            .storage().persistent()
            .get(&DataKey::TokenCategory(token.clone()));
        
        // If changing category, remove from old category list
        if let Some(old_cat) = old_category {
            if old_cat != category {
                Self::remove_token_from_category_list(&env, &token, old_cat);
            }
        }
        
        // Set new category
        env.storage().persistent().set(&DataKey::TokenCategory(token.clone()), &category);
        env.storage().persistent().extend_ttl(
            &DataKey::TokenCategory(token.clone()),
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        
        // Add to new category list if not already there
        if old_category != Some(category) {
            Self::add_token_to_category_list(&env, &token, category);
        }
        
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        events::emit_token_category_assigned(&env, token, category);
    }

    /// Remove category assignment from a token. Admin-gated.
    pub fn remove_token_category(env: Env, admin: Address, token: Address) {
        Self::require_not_globally_paused(&env);
        admin.require_auth();
        Self::require_admin(&env, &admin);
        
        let category_key = DataKey::TokenCategory(token.clone());
        let category: TokenCategory = env
            .storage().persistent()
            .get(&category_key)
            .expect("Token has no category assigned");
        
        Self::remove_token_from_category_list(&env, &token, category);
        env.storage().persistent().remove(&category_key);
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        
        events::emit_token_category_removed(&env, token);
    }

    /// Get the category assigned to a token, if any.
    pub fn get_token_category(env: Env, token: Address) -> Option<TokenCategory> {
        env.storage().persistent().get(&DataKey::TokenCategory(token))
    }

    /// Get all tokens in a specific category with pagination.
    pub fn get_tokens_by_category(
        env: Env,
        category: TokenCategory,
        offset: u32,
        limit: u32,
    ) -> Vec<Address> {
        let count: u32 = env
            .storage().instance()
            .get(&DataKey::CategoryTokenCount(category))
            .unwrap_or(0);
        
        let start = offset.min(count);
        let l = limit.min(DEFAULT_WHITELIST_PAGE_SIZE).min(count - start);
        
        let mut tokens = Vec::new(&env);
        for i in start..start + l {
            if let Some(token) = env
                .storage().persistent()
                .get::<_, Address>(&DataKey::CategoryTokenList(category, i))
            {
                tokens.push_back(token);
            }
        }
        
        tokens
    }

    /// Get the count of tokens in a specific category.
    pub fn get_category_token_count(env: Env, category: TokenCategory) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::CategoryTokenCount(category))
            .unwrap_or(0)
    }

    // ==================== HELPER FUNCTIONS ====================

    /// Add a token to a category list (internal helper).
    fn add_token_to_category_list(env: &Env, token: &Address, category: TokenCategory) {
        let count: u32 = env
            .storage().instance()
            .get(&DataKey::CategoryTokenCount(category))
            .unwrap_or(0);
        
        // Add token at the end of the list
        let list_key = DataKey::CategoryTokenList(category, count);
        env.storage().persistent().set(&list_key, token);
        env.storage().persistent().extend_ttl(
            &list_key,
            PERSISTENT_LIFETIME_THRESHOLD,
            PERSISTENT_BUMP_AMOUNT,
        );
        
        // Increment count
        env.storage().instance().set(&DataKey::CategoryTokenCount(category), &(count + 1));
        env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    /// Remove a token from a category list (internal helper).
    /// Uses swap-and-pop to maintain O(1) removal.
    fn remove_token_from_category_list(env: &Env, token: &Address, category: TokenCategory) {
        let count: u32 = env
            .storage().instance()
            .get(&DataKey::CategoryTokenCount(category))
            .unwrap_or(0);
        
        if count == 0 {
            return;
        }
        
        // Find the token's index
        let mut found_idx: Option<u32> = None;
        for i in 0..count {
            if let Some(t) = env
                .storage().persistent()
                .get::<_, Address>(&DataKey::CategoryTokenList(category, i))
            {
                if t == *token {
                    found_idx = Some(i);
                    break;
                }
            }
        }
        
        if let Some(idx) = found_idx {
            let last_idx = count - 1;
            
            // If not the last element, swap with last
            if idx != last_idx {
                if let Some(last_token) = env
                    .storage().persistent()
                    .get::<_, Address>(&DataKey::CategoryTokenList(category, last_idx))
                {
                    env.storage().persistent().set(
                        &DataKey::CategoryTokenList(category, idx),
                        &last_token,
                    );
                    env.storage().persistent().extend_ttl(
                        &DataKey::CategoryTokenList(category, idx),
                        PERSISTENT_LIFETIME_THRESHOLD,
                        PERSISTENT_BUMP_AMOUNT,
                    );
                }
            }
            
            // Remove the last element
            env.storage().persistent().remove(&DataKey::CategoryTokenList(category, last_idx));
            
            // Decrement count
            env.storage().instance().set(&DataKey::CategoryTokenCount(category), &last_idx);
            env.storage().instance().extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
        }
    }
}
