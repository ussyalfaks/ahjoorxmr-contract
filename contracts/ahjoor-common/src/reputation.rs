//! Cross-contract user reputation registry.
//!
//! Each Ahjoor contract judges users on its own signal: ROSCA has a credit
//! score, refunds have an abuse score, payments have a payment history. The
//! registry collects those signals in one place so any contract can see a
//! user's full picture.
//!
//! - The admin allowlists the contracts ("sources") that may report, each
//!   with a weight used for the combined score.
//! - An allowlisted source calls `report_signal` with the user's raw score in
//!   its own units and the same score normalized to `0..=MAX_SCORE`
//!   (higher is better). Only allowlisted sources can write.
//! - Anyone, including the user, can read a user's per-source signals and
//!   combined score with `get_signals` / `get_reputation`.
//!
//! The combined score is the weighted average of the normalized scores of the
//! sources that are currently allowlisted and have reported for the user.

use soroban_sdk::{contractclient, contracterror, contractevent, contracttype, Address, Env, Vec};

#[cfg(feature = "contract")]
use soroban_sdk::{contract, contractimpl, panic_with_error};

/// Upper bound of a normalized score (basis points; higher is better).
pub const MAX_SCORE: u32 = 10_000;
/// Normalized score of a user with no positive or negative history.
pub const NEUTRAL_SCORE: u32 = 5_000;
/// Maximum number of allowlisted sources.
pub const MAX_SOURCES: u32 = 10;
/// Default rate limit: signals per source per user per period (0 = unlimited).
pub const DEFAULT_RATE_LIMIT: u32 = 0;

#[cfg(feature = "contract")]
const INSTANCE_LIFETIME_THRESHOLD: u32 = 100_000;
#[cfg(feature = "contract")]
const INSTANCE_BUMP_AMOUNT: u32 = 120_000;
#[cfg(feature = "contract")]
const PERSISTENT_LIFETIME_THRESHOLD: u32 = 100_000;
#[cfg(feature = "contract")]
const PERSISTENT_BUMP_AMOUNT: u32 = 120_000;

#[contracterror]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReputationError {
    NotInitialized = 1,
    AlreadyInitialized = 2,
    /// Caller is not the registry admin.
    Unauthorized = 3,
    /// The reporting contract is not on the source allowlist.
    SourceNotAllowed = 4,
    /// Source weight must be greater than zero.
    InvalidWeight = 5,
    /// Normalized score must be within `0..=MAX_SCORE`.
    InvalidScore = 6,
    /// The allowlist already holds `MAX_SOURCES` sources.
    TooManySources = 7,
    /// Source has exceeded the max allowed signals for this user in the current
    /// rate-limit period.
    RateLimitExceeded = 8,
}

/// Rate-limit configuration set by the admin.
///
/// When `max_signals` is `0` the limit is disabled (unlimited signals).
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RateLimitConfig {
    /// Maximum number of signals a source may submit for the same user within
    /// one `period_ledgers`-long window. `0` means unlimited.
    pub max_signals: u32,
    /// Window length in ledgers. Ignored when `max_signals` is `0`.
    pub period_ledgers: u32,
}


#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReputationSignal {
    pub source: Address,
    /// Score in the source's own units (e.g. ROSCA credit score).
    pub raw_score: i128,
    /// Score normalized to `0..=MAX_SCORE`, higher is better.
    pub score: u32,
    pub updated_ledger: u32,
}

/// A source's contribution to a user's reputation.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceScore {
    pub source: Address,
    pub raw_score: i128,
    pub score: u32,
    pub weight: u32,
    pub updated_ledger: u32,
}

/// Per-source scores and the weighted combined score for a user.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Reputation {
    pub user: Address,
    pub sources: Vec<SourceScore>,
    /// Weighted average of `sources[].score`; `None` when no allowlisted
    /// source has reported for the user.
    pub combined_score: Option<u32>,
}

#[contracttype]
#[derive(Clone)]
pub enum ReputationDataKey {
    Admin,
    /// Vec<Address> — allowlisted sources, in the order they were added.
    Sources,
    /// u32 — weight of an allowlisted source.
    SourceWeight(Address),
    /// Vec<Address> — sources that have reported for a user (persistent).
    UserSources(Address),
    /// ReputationSignal — (user, source) → latest signal (persistent).
    Signal(Address, Address),
    /// RateLimitConfig — admin-configured rate-limit (instance storage).
    RateLimit,
    /// (ledger_window_start, count) — per-(source, user) signal counter
    /// for the current period (persistent storage).
    SignalCount(Address, Address),
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct ReputationSourceAllowed {
    pub source: Address,
    pub weight: u32,
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct ReputationSourceRemoved {
    pub source: Address,
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct ReputationSignalReported {
    pub source: Address,
    pub user: Address,
    pub raw_score: i128,
    pub score: u32,
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct ReputationRateLimitSet {
    pub max_signals: u32,
    pub period_ledgers: u32,
}

/// Interface used by other contracts to report to, or read from, the
/// registry without depending on the contract implementation.
#[contractclient(name = "ReputationRegistryClient")]
pub trait ReputationRegistryInterface {
    fn report_signal(env: Env, source: Address, user: Address, raw_score: i128, score: u32);

    fn get_reputation(env: Env, user: Address) -> Reputation;

    fn get_signals(env: Env, user: Address) -> Vec<ReputationSignal>;

    fn is_source_allowed(env: Env, source: Address) -> bool;

    /// Admin: configure the rate limit applied to every source.
    /// `max_signals = 0` disables the limit entirely.
    fn set_rate_limit(env: Env, admin: Address, max_signals: u32, period_ledgers: u32);

    /// Return the current rate-limit config, if one has been set.
    fn get_rate_limit(env: Env) -> Option<RateLimitConfig>;
}

#[cfg(feature = "contract")]
#[contract]
pub struct ReputationRegistryContract;

#[cfg(feature = "contract")]
#[contractimpl]
impl ReputationRegistryContract {
    pub fn initialize(env: Env, admin: Address) {
        if env.storage().instance().has(&ReputationDataKey::Admin) {
            panic_with_error!(&env, ReputationError::AlreadyInitialized);
        }
        env.storage().instance().set(&ReputationDataKey::Admin, &admin);
        env.storage()
            .instance()
            .set(&ReputationDataKey::Sources, &Vec::<Address>::new(&env));
        Self::bump_instance(&env);
    }

    pub fn get_admin(env: Env) -> Address {
        Self::admin(&env)
    }

    /// Admin: allowlist `source` (a contract address) with `weight` in the
    /// combined score, or update the weight of an allowlisted source.
    pub fn allow_source(env: Env, admin: Address, source: Address, weight: u32) {
        admin.require_auth();
        Self::require_admin(&env, &admin);
        if weight == 0 {
            panic_with_error!(&env, ReputationError::InvalidWeight);
        }
        let mut sources = Self::sources(&env);
        if !sources.contains(&source) {
            if sources.len() >= MAX_SOURCES {
                panic_with_error!(&env, ReputationError::TooManySources);
            }
            sources.push_back(source.clone());
            env.storage().instance().set(&ReputationDataKey::Sources, &sources);
        }
        env.storage()
            .instance()
            .set(&ReputationDataKey::SourceWeight(source.clone()), &weight);
        Self::bump_instance(&env);
        ReputationSourceAllowed { source, weight }.publish(&env);
    }

    /// Admin: remove `source` from the allowlist. It can no longer report,
    /// and its stored signals are left out of `get_reputation`.
    pub fn remove_source(env: Env, admin: Address, source: Address) {
        admin.require_auth();
        Self::require_admin(&env, &admin);
        let sources = Self::sources(&env);
        if !sources.contains(&source) {
            panic_with_error!(&env, ReputationError::SourceNotAllowed);
        }
        let mut kept = Vec::new(&env);
        for s in sources.iter() {
            if s != source {
                kept.push_back(s);
            }
        }
        env.storage().instance().set(&ReputationDataKey::Sources, &kept);
        env.storage()
            .instance()
            .remove(&ReputationDataKey::SourceWeight(source.clone()));
        Self::bump_instance(&env);
        ReputationSourceRemoved { source }.publish(&env);
    }

    pub fn get_sources(env: Env) -> Vec<Address> {
        Self::sources(&env)
    }

    pub fn get_source_weight(env: Env, source: Address) -> Option<u32> {
        env.storage()
            .instance()
            .get(&ReputationDataKey::SourceWeight(source))
    }

    pub fn is_source_allowed(env: Env, source: Address) -> bool {
        env.storage()
            .instance()
            .has(&ReputationDataKey::SourceWeight(source))
    }

    /// Admin: set the global rate limit for all sources.
    ///
    /// `max_signals` signals per source per user are allowed within any window
    /// of `period_ledgers` ledgers.  Setting `max_signals` to `0` disables the
    /// limit entirely (unlimited signals).  `period_ledgers` is ignored when
    /// `max_signals` is `0`.
    pub fn set_rate_limit(env: Env, admin: Address, max_signals: u32, period_ledgers: u32) {
        admin.require_auth();
        Self::require_admin(&env, &admin);
        let config = RateLimitConfig { max_signals, period_ledgers };
        env.storage().instance().set(&ReputationDataKey::RateLimit, &config);
        Self::bump_instance(&env);
        ReputationRateLimitSet { max_signals, period_ledgers }.publish(&env);
    }

    /// Return the current rate-limit configuration, if any has been set.
    pub fn get_rate_limit(env: Env) -> Option<RateLimitConfig> {
        env.storage().instance().get(&ReputationDataKey::RateLimit)
    }

    /// Allowlisted source: record `user`'s latest score from that source.
    /// `raw_score` is in the source's own units; `score` is the same value
    /// normalized to `0..=MAX_SCORE` (higher is better). Replaces the
    /// source's previous signal for the user.
    ///
    /// When a rate limit is configured, at most `max_signals` calls per source
    /// per user are accepted within each `period_ledgers` window.  Excess
    /// calls are rejected with `RateLimitExceeded`.
    pub fn report_signal(env: Env, source: Address, user: Address, raw_score: i128, score: u32) {
        source.require_auth();
        Self::admin(&env);
        if !Self::is_source_allowed(env.clone(), source.clone()) {
            panic_with_error!(&env, ReputationError::SourceNotAllowed);
        }
        if score > MAX_SCORE {
            panic_with_error!(&env, ReputationError::InvalidScore);
        }

        // ── Rate-limit check ─────────────────────────────────────────────────
        if let Some(cfg) = env
            .storage()
            .instance()
            .get::<_, RateLimitConfig>(&ReputationDataKey::RateLimit)
        {
            if cfg.max_signals > 0 && cfg.period_ledgers > 0 {
                let current_ledger = env.ledger().sequence();
                let count_key = ReputationDataKey::SignalCount(source.clone(), user.clone());
                // (window_start_ledger, signal_count_in_window)
                let (window_start, count): (u32, u32) = env
                    .storage()
                    .persistent()
                    .get(&count_key)
                    .unwrap_or((current_ledger, 0));

                let (new_start, new_count) =
                    if current_ledger.saturating_sub(window_start) >= cfg.period_ledgers {
                        // The old window has expired; start a fresh one.
                        (current_ledger, 1u32)
                    } else {
                        let next = count.saturating_add(1);
                        if next > cfg.max_signals {
                            panic_with_error!(&env, ReputationError::RateLimitExceeded);
                        }
                        (window_start, next)
                    };

                env.storage().persistent().set(&count_key, &(new_start, new_count));
                Self::bump_persistent(&env, &count_key);
            }
        }
        // ─────────────────────────────────────────────────────────────────────

        let signal = ReputationSignal {
            source: source.clone(),
            raw_score,
            score,
            updated_ledger: env.ledger().sequence(),
        };
        let signal_key = ReputationDataKey::Signal(user.clone(), source.clone());
        env.storage().persistent().set(&signal_key, &signal);
        Self::bump_persistent(&env, &signal_key);

        let user_key = ReputationDataKey::UserSources(user.clone());
        let mut user_sources: Vec<Address> = env
            .storage()
            .persistent()
            .get(&user_key)
            .unwrap_or(Vec::new(&env));
        if !user_sources.contains(&source) {
            user_sources.push_back(source.clone());
            env.storage().persistent().set(&user_key, &user_sources);
        }
        Self::bump_persistent(&env, &user_key);
        Self::bump_instance(&env);

        ReputationSignalReported { source, user, raw_score, score }.publish(&env);
    }

    /// Every signal stored for `user`, including ones from sources that have
    /// since been removed from the allowlist.
    pub fn get_signals(env: Env, user: Address) -> Vec<ReputationSignal> {
        let mut out = Vec::new(&env);
        for source in Self::user_sources(&env, &user).iter() {
            if let Some(signal) = env
                .storage()
                .persistent()
                .get::<_, ReputationSignal>(&ReputationDataKey::Signal(user.clone(), source))
            {
                out.push_back(signal);
            }
        }
        out
    }

    /// Per-source scores from currently allowlisted sources and their
    /// weighted combined score.
    pub fn get_reputation(env: Env, user: Address) -> Reputation {
        let mut sources = Vec::new(&env);
        let mut weighted_sum: u64 = 0;
        let mut total_weight: u64 = 0;
        for signal in Self::get_signals(env.clone(), user.clone()).iter() {
            let weight: Option<u32> = env
                .storage()
                .instance()
                .get(&ReputationDataKey::SourceWeight(signal.source.clone()));
            let weight = match weight {
                Some(w) => w,
                None => continue,
            };
            weighted_sum += signal.score as u64 * weight as u64;
            total_weight += weight as u64;
            sources.push_back(SourceScore {
                source: signal.source,
                raw_score: signal.raw_score,
                score: signal.score,
                weight,
                updated_ledger: signal.updated_ledger,
            });
        }
        let combined_score = if total_weight > 0 {
            Some((weighted_sum / total_weight) as u32)
        } else {
            None
        };
        Reputation { user, sources, combined_score }
    }

    // ── Helpers ──────────────────────────────────────────────────────────────

    fn admin(env: &Env) -> Address {
        match env.storage().instance().get(&ReputationDataKey::Admin) {
            Some(a) => a,
            None => panic_with_error!(env, ReputationError::NotInitialized),
        }
    }

    fn require_admin(env: &Env, caller: &Address) {
        if *caller != Self::admin(env) {
            panic_with_error!(env, ReputationError::Unauthorized);
        }
    }

    fn sources(env: &Env) -> Vec<Address> {
        env.storage()
            .instance()
            .get(&ReputationDataKey::Sources)
            .unwrap_or(Vec::new(env))
    }

    fn user_sources(env: &Env, user: &Address) -> Vec<Address> {
        env.storage()
            .persistent()
            .get(&ReputationDataKey::UserSources(user.clone()))
            .unwrap_or(Vec::new(env))
    }

    fn bump_instance(env: &Env) {
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_LIFETIME_THRESHOLD, INSTANCE_BUMP_AMOUNT);
    }

    fn bump_persistent(env: &Env, key: &ReputationDataKey) {
        env.storage()
            .persistent()
            .extend_ttl(key, PERSISTENT_LIFETIME_THRESHOLD, PERSISTENT_BUMP_AMOUNT);
    }
}

#[cfg(all(test, feature = "contract"))]
mod tests {
    use super::*;
    use soroban_sdk::testutils::{Address as _, Ledger as _};

    struct Setup {
        env: Env,
        client: ReputationRegistryContractClient<'static>,
        admin: Address,
        rosca: Address,
        refund: Address,
        user: Address,
    }

    fn setup() -> Setup {
        let env = Env::default();
        env.mock_all_auths();
        let id = env.register(ReputationRegistryContract, ());
        let client = ReputationRegistryContractClient::new(&env, &id);
        let admin = Address::generate(&env);
        client.initialize(&admin);
        let rosca = Address::generate(&env);
        let refund = Address::generate(&env);
        let user = Address::generate(&env);
        Setup { env, client, admin, rosca, refund, user }
    }

    #[test]
    fn test_no_signals_has_no_combined_score() {
        let s = setup();
        let rep = s.client.get_reputation(&s.user);
        assert_eq!(rep.sources.len(), 0);
        assert_eq!(rep.combined_score, None);
        assert_eq!(s.client.get_signals(&s.user).len(), 0);
    }

    #[test]
    fn test_combined_score_is_weighted_average() {
        let s = setup();
        s.client.allow_source(&s.admin, &s.rosca, &3);
        s.client.allow_source(&s.admin, &s.refund, &1);

        s.client.report_signal(&s.rosca, &s.user, &40, &8_000);
        s.client.report_signal(&s.refund, &s.user, &20, &4_000);

        let rep = s.client.get_reputation(&s.user);
        assert_eq!(rep.sources.len(), 2);
        // (8_000 * 3 + 4_000 * 1) / 4 = 7_000
        assert_eq!(rep.combined_score, Some(7_000));
        let rosca = rep.sources.get(0).unwrap();
        assert_eq!(rosca.source, s.rosca);
        assert_eq!(rosca.raw_score, 40);
        assert_eq!(rosca.score, 8_000);
        assert_eq!(rosca.weight, 3);
    }

    #[test]
    fn test_report_replaces_previous_signal() {
        let s = setup();
        s.client.allow_source(&s.admin, &s.rosca, &1);
        s.client.report_signal(&s.rosca, &s.user, &10, &5_100);
        s.client.report_signal(&s.rosca, &s.user, &-20, &4_800);

        let signals = s.client.get_signals(&s.user);
        assert_eq!(signals.len(), 1);
        assert_eq!(signals.get(0).unwrap().raw_score, -20);
        assert_eq!(s.client.get_reputation(&s.user).combined_score, Some(4_800));
    }

    #[test]
    fn test_updated_ledger_tracks_latest_report() {
        let s = setup();
        s.client.allow_source(&s.admin, &s.rosca, &1);

        s.env.ledger().with_mut(|l| l.sequence_number = 100);
        s.client.report_signal(&s.rosca, &s.user, &10, &6_000);
        assert_eq!(s.client.get_signals(&s.user).get(0).unwrap().updated_ledger, 100);

        // A newer report resets the signal's age.
        s.env.ledger().with_mut(|l| l.sequence_number = 500);
        s.client.report_signal(&s.rosca, &s.user, &10, &6_000);
        assert_eq!(s.client.get_signals(&s.user).get(0).unwrap().updated_ledger, 500);
        let rep = s.client.get_reputation(&s.user);
        assert_eq!(rep.sources.get(0).unwrap().updated_ledger, 500);
    }

    #[test]
    fn test_source_correction_leaves_other_sources_unchanged() {
        let s = setup();
        s.client.allow_source(&s.admin, &s.rosca, &1);
        s.client.allow_source(&s.admin, &s.refund, &1);
        s.client.report_signal(&s.rosca, &s.user, &0, &2_000);
        s.client.report_signal(&s.refund, &s.user, &7, &8_000);

        // The reporting source corrects its own signal.
        s.client.report_signal(&s.rosca, &s.user, &0, &6_000);

        let signals = s.client.get_signals(&s.user);
        assert_eq!(signals.len(), 2);
        let other = signals.get(1).unwrap();
        assert_eq!(other.source, s.refund);
        assert_eq!(other.raw_score, 7);
        assert_eq!(other.score, 8_000);
        assert_eq!(s.client.get_reputation(&s.user).combined_score, Some(7_000));
    }

    #[test]
    fn test_removed_source_excluded_from_reputation() {
        let s = setup();
        s.client.allow_source(&s.admin, &s.rosca, &1);
        s.client.allow_source(&s.admin, &s.refund, &1);
        s.client.report_signal(&s.rosca, &s.user, &0, &9_000);
        s.client.report_signal(&s.refund, &s.user, &0, &1_000);

        s.client.remove_source(&s.admin, &s.refund);

        assert!(!s.client.is_source_allowed(&s.refund));
        let rep = s.client.get_reputation(&s.user);
        assert_eq!(rep.sources.len(), 1);
        assert_eq!(rep.combined_score, Some(9_000));
        // The stored signal is still visible to the user.
        assert_eq!(s.client.get_signals(&s.user).len(), 2);
    }

    #[test]
    fn test_allow_source_updates_weight() {
        let s = setup();
        s.client.allow_source(&s.admin, &s.rosca, &1);
        s.client.allow_source(&s.admin, &s.rosca, &5);
        assert_eq!(s.client.get_source_weight(&s.rosca), Some(5));
        assert_eq!(s.client.get_sources().len(), 1);
    }

    #[test]
    #[should_panic(expected = "Error(Contract, #4)")]
    fn test_non_allowlisted_source_cannot_report() {
        let s = setup();
        s.client.report_signal(&s.rosca, &s.user, &0, &5_000);
    }

    #[test]
    #[should_panic(expected = "Error(Contract, #4)")]
    fn test_removed_source_cannot_report() {
        let s = setup();
        s.client.allow_source(&s.admin, &s.rosca, &1);
        s.client.remove_source(&s.admin, &s.rosca);
        s.client.report_signal(&s.rosca, &s.user, &0, &5_000);
    }

    #[test]
    #[should_panic(expected = "Error(Contract, #6)")]
    fn test_score_above_max_rejected() {
        let s = setup();
        s.client.allow_source(&s.admin, &s.rosca, &1);
        s.client.report_signal(&s.rosca, &s.user, &0, &(MAX_SCORE + 1));
    }

    #[test]
    #[should_panic(expected = "Error(Contract, #3)")]
    fn test_non_admin_cannot_allow_source() {
        let s = setup();
        let stranger = Address::generate(&s.env);
        s.client.allow_source(&stranger, &s.rosca, &1);
    }

    #[test]
    #[should_panic(expected = "Error(Contract, #5)")]
    fn test_zero_weight_rejected() {
        let s = setup();
        s.client.allow_source(&s.admin, &s.rosca, &0);
    }

    #[test]
    #[should_panic(expected = "Error(Contract, #7)")]
    fn test_source_cap_enforced() {
        let s = setup();
        for _ in 0..=MAX_SOURCES {
            s.client.allow_source(&s.admin, &Address::generate(&s.env), &1);
        }
    }

    #[test]
    #[should_panic(expected = "Error(Contract, #2)")]
    fn test_initialize_twice_fails() {
        let s = setup();
        s.client.initialize(&s.admin);
    }

    // ── Rate-limit tests ──────────────────────────────────────────────────────

    #[test]
    fn test_no_rate_limit_by_default() {
        let s = setup();
        s.client.allow_source(&s.admin, &s.rosca, &1);
        // With no rate limit configured, many reports for the same user succeed.
        s.client.report_signal(&s.rosca, &s.user, &1, &5_000);
        s.client.report_signal(&s.rosca, &s.user, &2, &5_000);
        s.client.report_signal(&s.rosca, &s.user, &3, &5_000);
        // All still visible (last one wins in the Signal store).
        assert_eq!(s.client.get_signals(&s.user).len(), 1);
    }

    #[test]
    fn test_set_and_get_rate_limit() {
        let s = setup();
        assert_eq!(s.client.get_rate_limit(), None);
        s.client.set_rate_limit(&s.admin, &2, &100);
        let cfg = s.client.get_rate_limit().unwrap();
        assert_eq!(cfg.max_signals, 2);
        assert_eq!(cfg.period_ledgers, 100);
    }

    #[test]
    #[should_panic(expected = "Error(Contract, #8)")]
    fn test_rate_limit_blocks_excess_signals_same_window() {
        let s = setup();
        s.client.allow_source(&s.admin, &s.rosca, &1);
        // Allow 2 signals per 100-ledger window.
        s.client.set_rate_limit(&s.admin, &2, &100);

        s.client.report_signal(&s.rosca, &s.user, &1, &5_000); // 1st — ok
        s.client.report_signal(&s.rosca, &s.user, &2, &5_000); // 2nd — ok
        s.client.report_signal(&s.rosca, &s.user, &3, &5_000); // 3rd — rejected
    }

    #[test]
    fn test_rate_limit_resets_after_period() {
        let s = setup();
        s.client.allow_source(&s.admin, &s.rosca, &1);
        // 1 signal per 10-ledger window.
        s.client.set_rate_limit(&s.admin, &1, &10);

        s.client.report_signal(&s.rosca, &s.user, &1, &5_000); // 1st — ok

        // Advance the ledger beyond the window.
        s.env.ledger().with_mut(|li| li.sequence_number += 10);

        // A fresh window starts; this should succeed.
        s.client.report_signal(&s.rosca, &s.user, &2, &6_000);
        let sig = s.client.get_signals(&s.user).get(0).unwrap();
        assert_eq!(sig.raw_score, 2);
    }

    #[test]
    fn test_rate_limit_independent_per_source_and_user() {
        let s = setup();
        s.client.allow_source(&s.admin, &s.rosca, &1);
        s.client.allow_source(&s.admin, &s.refund, &1);
        s.client.set_rate_limit(&s.admin, &1, &100);

        let other_user = soroban_sdk::Address::generate(&s.env);

        // source=rosca, user=user: 1st signal — ok
        s.client.report_signal(&s.rosca, &s.user, &1, &5_000);
        // source=refund, user=user: independent counter — ok
        s.client.report_signal(&s.refund, &s.user, &1, &5_000);
        // source=rosca, user=other_user: independent counter — ok
        s.client.report_signal(&s.rosca, &other_user, &1, &5_000);
    }

    #[test]
    #[should_panic(expected = "Error(Contract, #8)")]
    fn test_rate_limit_independent_per_source_excess() {
        let s = setup();
        s.client.allow_source(&s.admin, &s.rosca, &1);
        s.client.allow_source(&s.admin, &s.refund, &1);
        s.client.set_rate_limit(&s.admin, &1, &100);

        // rosca + user: 1st ok
        s.client.report_signal(&s.rosca, &s.user, &1, &5_000);
        // refund + user: independent, also ok
        s.client.report_signal(&s.refund, &s.user, &1, &5_000);
        // rosca + user: 2nd in same window — rejected
        s.client.report_signal(&s.rosca, &s.user, &2, &5_500);
    }

    #[test]
    fn test_zero_max_signals_disables_limit() {
        let s = setup();
        s.client.allow_source(&s.admin, &s.rosca, &1);
        // Set max_signals = 0 to disable.
        s.client.set_rate_limit(&s.admin, &0, &100);

        // Any number of signals should succeed.
        s.client.report_signal(&s.rosca, &s.user, &1, &5_000);
        s.client.report_signal(&s.rosca, &s.user, &2, &5_000);
        s.client.report_signal(&s.rosca, &s.user, &3, &5_000);
    }

    #[test]
    #[should_panic(expected = "Error(Contract, #3)")]
    fn test_non_admin_cannot_set_rate_limit() {
        let s = setup();
        let stranger = soroban_sdk::Address::generate(&s.env);
        s.client.set_rate_limit(&stranger, &1, &100);
    }
}
