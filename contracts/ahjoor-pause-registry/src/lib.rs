#![no_std]
//! Global pause registry.
//!
//! One switch for the whole protocol: a guardian multisig (M-of-N signer set)
//! calls `pause_all` / `resume_all`, and every Ahjoor contract consults
//! `is_paused` in addition to its own local pause flag. An incident therefore
//! needs one transaction instead of one per contract.
//!
//! Multisig model: the approving guardians are passed in `approvers`; each one
//! must authorize the call and enough distinct registered guardians must be
//! present. No proposal state is kept, so a pause lands in a single
//! transaction.
//!
//! Thresholds: pausing (`pause_all`, `pause_contract`, `confirm_pause`) needs
//! `pause_threshold` approvals, while resuming and every configuration change
//! needs the broader `resume_threshold`. `pause_threshold <= resume_threshold
//! <= guardians` always holds.
//!
//! Expiry: with a non-zero `max_pause_duration`, a global pause lapses on its
//! own once that many seconds pass without guardians re-confirming it via
//! `confirm_pause`, so a lost guardian set cannot freeze the protocol forever.
//!
//! History: every pause, resume, re-confirmation and expiry is appended to an
//! on-chain log readable through `get_pause_history`.

use soroban_sdk::{
    contract, contracterror, contractevent, contractimpl, contracttype, panic_with_error, Address,
    Env, String, Vec,
};

const INSTANCE_TTL_THRESHOLD: u32 = 17_280 * 30;
const INSTANCE_TTL_BUMP: u32 = 17_280 * 60;
const PERSISTENT_TTL_THRESHOLD: u32 = 17_280 * 30;
const PERSISTENT_TTL_BUMP: u32 = 17_280 * 60;
/// Upper bound on the guardian set so approval checks stay cheap.
pub const MAX_GUARDIANS: u32 = 20;
/// Largest page `get_pause_history` returns in one call.
pub const MAX_HISTORY_PAGE: u32 = 50;

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum PauseRegistryError {
    AlreadyInitialized = 1,
    NotInitialized = 2,
    /// Threshold is 0 or larger than the guardian set.
    InvalidThreshold = 3,
    /// Guardian set is empty, too large, or contains duplicates.
    InvalidGuardians = 4,
    /// An approver is not a registered guardian.
    NotGuardian = 5,
    /// The same approver was listed twice.
    DuplicateApprover = 6,
    /// Fewer distinct guardian approvals than the threshold.
    ThresholdNotMet = 7,
    AlreadyPaused = 8,
    NotPaused = 9,
    /// `expire_pause` was called before the maximum pause duration elapsed,
    /// or no maximum duration is configured.
    PauseNotExpired = 10,
}

#[contracttype]
#[derive(Clone)]
enum DataKey {
    Guardians,
    /// Resume threshold (also the "initialized" marker).
    Threshold,
    Paused,
    ScopedPaused(Address),
    ScopedPauseReason(Address),
    /// Approvals needed to pause; falls back to `Threshold` when unset.
    PauseThreshold,
    /// Maximum global pause length in seconds; 0 / unset = no expiry.
    MaxPauseDuration,
    /// Ledger timestamp the global pause was set or last re-confirmed.
    PausedAt,
    /// Number of entries in the pause history log.
    HistoryCount,
    /// Pause history entry by index (0-based, oldest first).
    History(u32),
}

#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GuardianConfig {
    pub guardians: Vec<Address>,
    /// Distinct guardian approvals needed to pause.
    pub pause_threshold: u32,
    /// Distinct guardian approvals needed to resume or change configuration.
    pub resume_threshold: u32,
}

#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PauseAction {
    Pause,
    Resume,
    /// Guardians re-confirmed an active global pause, restarting its expiry.
    Confirm,
    /// A global pause lapsed after the maximum pause duration.
    Expire,
}

/// One entry of the pause history log.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PauseRecord {
    pub action: PauseAction,
    /// `None` for the global pause, `Some(contract)` for a scoped pause.
    pub contract: Option<Address>,
    /// Reason supplied with a pause; `None` for resume / confirm / expire.
    pub reason: Option<String>,
    /// Guardians that approved the action; empty for an expiry.
    pub approvers: Vec<Address>,
    pub ledger: u32,
    pub timestamp: u64,
}

#[contractevent(topics = ["pause_all"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GlobalPaused {
    pub approvers: Vec<Address>,
    pub reason: String,
}

#[contractevent(topics = ["resume_all"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GlobalResumed {
    pub approvers: Vec<Address>,
}

#[contractevent(topics = ["pause_confirmed"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GlobalPauseConfirmed {
    pub approvers: Vec<Address>,
    /// New expiry timestamp, or `None` when no maximum duration is set.
    pub expires_at: Option<u64>,
}

#[contractevent(topics = ["pause_expired"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GlobalPauseExpired {
    pub paused_at: u64,
    pub expired_at: u64,
}

#[contractevent(topics = ["max_pause_set"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MaxPauseDurationUpdated {
    pub max_duration: u64,
}

#[contractevent(topics = ["thresholds_set"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ThresholdsUpdated {
    pub pause_threshold: u32,
    pub resume_threshold: u32,
}

#[contractevent(topics = ["guardians_set"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GuardiansUpdated {
    pub guardians: Vec<Address>,
    pub threshold: u32,
}

#[contractevent(topics = ["contract_paused"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContractPaused {
    #[topic]
    pub contract: Address,
    pub approvers: Vec<Address>,
    pub reason: String,
}

#[contractevent(topics = ["contract_resumed"])]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContractResumed {
    #[topic]
    pub contract: Address,
    pub approvers: Vec<Address>,
}

#[contract]
pub struct PauseRegistryContract;

#[contractimpl]
impl PauseRegistryContract {
    /// One-time setup of the guardian multisig. Pause and resume thresholds
    /// both start at `threshold`; use `set_thresholds` to lower the pause
    /// threshold afterwards. No maximum pause duration is set.
    pub fn initialize(env: Env, guardians: Vec<Address>, threshold: u32) {
        if env.storage().instance().has(&DataKey::Threshold) {
            panic_with_error!(&env, PauseRegistryError::AlreadyInitialized);
        }
        Self::store_guardians(&env, &guardians, threshold, threshold);
        env.storage().instance().set(&DataKey::Paused, &false);
        Self::bump(&env);
    }

    /// Pauses every contract that consults this registry. Needs
    /// `pause_threshold` approvals. A previous pause that has already
    /// expired is settled (with its expiry event) before the new one starts.
    pub fn pause_all(env: Env, approvers: Vec<Address>, reason: String) {
        Self::require_pause_quorum(&env, &approvers);
        Self::settle_expired(&env);
        if Self::is_paused(env.clone()) {
            panic_with_error!(&env, PauseRegistryError::AlreadyPaused);
        }
        env.storage().instance().set(&DataKey::Paused, &true);
        env.storage()
            .instance()
            .set(&DataKey::PausedAt, &env.ledger().timestamp());
        Self::bump(&env);
        Self::record(
            &env,
            PauseAction::Pause,
            None,
            Some(reason.clone()),
            approvers.clone(),
        );
        GlobalPaused { approvers, reason }.publish(&env);
    }

    /// Lifts the global pause. Needs `resume_threshold` approvals. Contracts
    /// with their own local pause flag set stay paused until that flag is
    /// cleared too.
    pub fn resume_all(env: Env, approvers: Vec<Address>) {
        Self::require_resume_quorum(&env, &approvers);
        if !Self::is_paused(env.clone()) {
            panic_with_error!(&env, PauseRegistryError::NotPaused);
        }
        env.storage().instance().set(&DataKey::Paused, &false);
        env.storage().instance().remove(&DataKey::PausedAt);
        Self::bump(&env);
        Self::record(&env, PauseAction::Resume, None, None, approvers.clone());
        GlobalResumed { approvers }.publish(&env);
    }

    /// Re-confirms an active global pause, restarting its expiry clock.
    /// Needs `pause_threshold` approvals, the same as pausing.
    pub fn confirm_pause(env: Env, approvers: Vec<Address>) {
        Self::require_pause_quorum(&env, &approvers);
        if !Self::is_paused(env.clone()) {
            panic_with_error!(&env, PauseRegistryError::NotPaused);
        }
        env.storage()
            .instance()
            .set(&DataKey::PausedAt, &env.ledger().timestamp());
        Self::bump(&env);
        Self::record(&env, PauseAction::Confirm, None, None, approvers.clone());
        GlobalPauseConfirmed {
            approvers,
            expires_at: Self::get_pause_expiry(env.clone()),
        }
        .publish(&env);
    }

    /// Permissionless: clears a global pause whose maximum duration has
    /// elapsed and emits `GlobalPauseExpired`. `is_paused` already reports
    /// `false` once the duration passes; this only settles storage and makes
    /// the expiry visible as an event and in the history.
    pub fn expire_pause(env: Env) {
        if !Self::stored_paused(&env) {
            panic_with_error!(&env, PauseRegistryError::NotPaused);
        }
        if !Self::settle_expired(&env) {
            panic_with_error!(&env, PauseRegistryError::PauseNotExpired);
        }
        Self::bump(&env);
    }

    /// Sets the maximum length, in seconds, of a global pause before it
    /// lapses unless re-confirmed. `0` disables expiry. Applies to an active
    /// pause too. Needs `resume_threshold` approvals.
    pub fn set_max_pause_duration(env: Env, approvers: Vec<Address>, max_duration: u64) {
        Self::require_resume_quorum(&env, &approvers);
        // A pause set before expiry existed has no start time: start its
        // clock now rather than letting it lapse immediately.
        if Self::stored_paused(&env) && !env.storage().instance().has(&DataKey::PausedAt) {
            env.storage()
                .instance()
                .set(&DataKey::PausedAt, &env.ledger().timestamp());
        }
        env.storage()
            .instance()
            .set(&DataKey::MaxPauseDuration, &max_duration);
        Self::bump(&env);
        MaxPauseDurationUpdated { max_duration }.publish(&env);
    }

    /// Pauses a single contract while leaving the rest of the protocol running.
    /// Needs `pause_threshold` approvals.
    pub fn pause_contract(env: Env, approvers: Vec<Address>, contract: Address, reason: String) {
        Self::require_pause_quorum(&env, &approvers);
        if Self::is_contract_paused(env.clone(), contract.clone()) {
            panic_with_error!(&env, PauseRegistryError::AlreadyPaused);
        }
        let key = DataKey::ScopedPaused(contract.clone());
        env.storage().persistent().set(&key, &true);
        env.storage().persistent().extend_ttl(
            &key,
            PERSISTENT_TTL_THRESHOLD,
            PERSISTENT_TTL_BUMP,
        );
        let reason_key = DataKey::ScopedPauseReason(contract.clone());
        env.storage().persistent().set(&reason_key, &reason);
        env.storage().persistent().extend_ttl(
            &reason_key,
            PERSISTENT_TTL_THRESHOLD,
            PERSISTENT_TTL_BUMP,
        );
        Self::bump(&env);
        Self::record(
            &env,
            PauseAction::Pause,
            Some(contract.clone()),
            Some(reason.clone()),
            approvers.clone(),
        );
        ContractPaused { contract, approvers, reason }.publish(&env);
    }

    /// Lifts a pause scoped to a single contract. Needs `resume_threshold`
    /// approvals.
    pub fn resume_contract(env: Env, approvers: Vec<Address>, contract: Address) {
        Self::require_resume_quorum(&env, &approvers);
        if !Self::is_contract_paused(env.clone(), contract.clone()) {
            panic_with_error!(&env, PauseRegistryError::NotPaused);
        }
        let key = DataKey::ScopedPaused(contract.clone());
        env.storage().persistent().remove(&key);
        let reason_key = DataKey::ScopedPauseReason(contract.clone());
        env.storage().persistent().remove(&reason_key);
        Self::bump(&env);
        Self::record(
            &env,
            PauseAction::Resume,
            Some(contract.clone()),
            None,
            approvers.clone(),
        );
        ContractResumed { contract, approvers }.publish(&env);
    }

    /// Alias for `pause_contract`: pauses a single contract address.
    pub fn pause_scoped(env: Env, approvers: Vec<Address>, contract: Address, reason: String) {
        Self::pause_contract(env, approvers, contract, reason);
    }

    /// Alias for `resume_contract`: resumes a single contract address.
    pub fn resume_scoped(env: Env, approvers: Vec<Address>, contract: Address) {
        Self::resume_contract(env, approvers, contract);
    }

    /// Rotates the guardian set; requires the *current* set's
    /// `resume_threshold`. Both thresholds are reset to `threshold`; call
    /// `set_thresholds` afterwards to split them again.
    pub fn set_guardians(env: Env, approvers: Vec<Address>, guardians: Vec<Address>, threshold: u32) {
        Self::require_resume_quorum(&env, &approvers);
        Self::store_guardians(&env, &guardians, threshold, threshold);
        Self::bump(&env);
        GuardiansUpdated { guardians, threshold }.publish(&env);
    }

    /// Sets separate pause and resume thresholds for the current guardian
    /// set. Requires `pause_threshold <= resume_threshold <= guardians` and
    /// the current `resume_threshold` of approvals.
    pub fn set_thresholds(
        env: Env,
        approvers: Vec<Address>,
        pause_threshold: u32,
        resume_threshold: u32,
    ) {
        Self::require_resume_quorum(&env, &approvers);
        let cfg = Self::get_guardian_config(env.clone());
        Self::store_guardians(&env, &cfg.guardians, pause_threshold, resume_threshold);
        Self::bump(&env);
        ThresholdsUpdated {
            pause_threshold,
            resume_threshold,
        }
        .publish(&env);
    }

    /// `true` while a global pause is in force. Returns `false` once the
    /// maximum pause duration has elapsed since the pause was set or last
    /// re-confirmed, even before `expire_pause` settles it.
    pub fn is_paused(env: Env) -> bool {
        if !Self::stored_paused(&env) {
            return false;
        }
        match Self::get_pause_expiry(env.clone()) {
            Some(expires_at) => env.ledger().timestamp() < expires_at,
            None => true,
        }
    }

    /// Timestamp at which the current global pause lapses, or `None` when the
    /// protocol is not paused or no maximum pause duration is set.
    pub fn get_pause_expiry(env: Env) -> Option<u64> {
        if !Self::stored_paused(&env) {
            return None;
        }
        let max = Self::get_max_pause_duration(env.clone());
        if max == 0 {
            return None;
        }
        let paused_at: u64 = env
            .storage()
            .instance()
            .get(&DataKey::PausedAt)
            .unwrap_or(0);
        Some(paused_at.saturating_add(max))
    }

    /// Maximum global pause length in seconds; `0` means no expiry.
    pub fn get_max_pause_duration(env: Env) -> u64 {
        env.storage()
            .instance()
            .get(&DataKey::MaxPauseDuration)
            .unwrap_or(0)
    }

    pub fn is_contract_paused(env: Env, contract: Address) -> bool {
        env.storage()
            .persistent()
            .get(&DataKey::ScopedPaused(contract))
            .unwrap_or(false)
    }

    /// Alias for `is_contract_paused`.
    pub fn is_scoped_paused(env: Env, contract: Address) -> bool {
        Self::is_contract_paused(env, contract)
    }

    pub fn get_contract_pause_reason(env: Env, contract: Address) -> Option<String> {
        env.storage()
            .persistent()
            .get(&DataKey::ScopedPauseReason(contract))
    }

    pub fn get_guardian_config(env: Env) -> GuardianConfig {
        let resume_threshold: u32 = env
            .storage()
            .instance()
            .get(&DataKey::Threshold)
            .unwrap_or_else(|| panic_with_error!(&env, PauseRegistryError::NotInitialized));
        let pause_threshold: u32 = env
            .storage()
            .instance()
            .get(&DataKey::PauseThreshold)
            .unwrap_or(resume_threshold);
        let guardians: Vec<Address> = env.storage().instance().get(&DataKey::Guardians).unwrap();
        GuardianConfig {
            guardians,
            pause_threshold,
            resume_threshold,
        }
    }

    /// Total number of entries in the pause history.
    pub fn get_pause_history_count(env: Env) -> u32 {
        env.storage()
            .instance()
            .get(&DataKey::HistoryCount)
            .unwrap_or(0)
    }

    /// Pause history, oldest first: up to `limit` entries (capped at
    /// `MAX_HISTORY_PAGE`) starting at index `start`.
    pub fn get_pause_history(env: Env, start: u32, limit: u32) -> Vec<PauseRecord> {
        let count = Self::get_pause_history_count(env.clone());
        let limit = if limit > MAX_HISTORY_PAGE {
            MAX_HISTORY_PAGE
        } else {
            limit
        };
        let end = start.saturating_add(limit).min(count);
        let mut out = Vec::new(&env);
        let mut i = start;
        while i < end {
            if let Some(rec) = env
                .storage()
                .persistent()
                .get::<DataKey, PauseRecord>(&DataKey::History(i))
            {
                out.push_back(rec);
            }
            i += 1;
        }
        out
    }

    // ── internals ────────────────────────────────────────────────────────────

    fn store_guardians(
        env: &Env,
        guardians: &Vec<Address>,
        pause_threshold: u32,
        resume_threshold: u32,
    ) {
        let n = guardians.len();
        if n == 0 || n > MAX_GUARDIANS {
            panic_with_error!(env, PauseRegistryError::InvalidGuardians);
        }
        for i in 0..n {
            let g = guardians.get_unchecked(i);
            for j in (i + 1)..n {
                if guardians.get_unchecked(j) == g {
                    panic_with_error!(env, PauseRegistryError::InvalidGuardians);
                }
            }
        }
        if pause_threshold == 0 || pause_threshold > resume_threshold || resume_threshold > n {
            panic_with_error!(env, PauseRegistryError::InvalidThreshold);
        }
        env.storage().instance().set(&DataKey::Guardians, guardians);
        env.storage().instance().set(&DataKey::Threshold, &resume_threshold);
        env.storage()
            .instance()
            .set(&DataKey::PauseThreshold, &pause_threshold);
    }

    fn require_pause_quorum(env: &Env, approvers: &Vec<Address>) {
        let cfg = Self::get_guardian_config(env.clone());
        Self::require_quorum(env, &cfg.guardians, approvers, cfg.pause_threshold);
    }

    fn require_resume_quorum(env: &Env, approvers: &Vec<Address>) {
        let cfg = Self::get_guardian_config(env.clone());
        Self::require_quorum(env, &cfg.guardians, approvers, cfg.resume_threshold);
    }

    /// Every approver must be a distinct registered guardian that authorized
    /// this call, and there must be at least `threshold` of them.
    fn require_quorum(
        env: &Env,
        guardians: &Vec<Address>,
        approvers: &Vec<Address>,
        threshold: u32,
    ) {
        let n = approvers.len();
        for i in 0..n {
            let a = approvers.get_unchecked(i);
            if !guardians.contains(&a) {
                panic_with_error!(env, PauseRegistryError::NotGuardian);
            }
            for j in (i + 1)..n {
                if approvers.get_unchecked(j) == a {
                    panic_with_error!(env, PauseRegistryError::DuplicateApprover);
                }
            }
        }
        if n < threshold {
            panic_with_error!(env, PauseRegistryError::ThresholdNotMet);
        }
        for a in approvers.iter() {
            a.require_auth();
        }
    }

    /// Raw stored pause flag, ignoring expiry.
    fn stored_paused(env: &Env) -> bool {
        env.storage().instance().get(&DataKey::Paused).unwrap_or(false)
    }

    /// Clears a stored global pause whose maximum duration has elapsed,
    /// recording and emitting the expiry. Returns `true` if it did so.
    fn settle_expired(env: &Env) -> bool {
        let expires_at = match Self::get_pause_expiry(env.clone()) {
            Some(t) => t,
            None => return false,
        };
        let now = env.ledger().timestamp();
        if now < expires_at {
            return false;
        }
        let paused_at: u64 = env
            .storage()
            .instance()
            .get(&DataKey::PausedAt)
            .unwrap_or(0);
        env.storage().instance().set(&DataKey::Paused, &false);
        env.storage().instance().remove(&DataKey::PausedAt);
        Self::record(env, PauseAction::Expire, None, None, Vec::new(env));
        GlobalPauseExpired {
            paused_at,
            expired_at: expires_at,
        }
        .publish(env);
        true
    }

    fn record(
        env: &Env,
        action: PauseAction,
        contract: Option<Address>,
        reason: Option<String>,
        approvers: Vec<Address>,
    ) {
        let idx = Self::get_pause_history_count(env.clone());
        let key = DataKey::History(idx);
        env.storage().persistent().set(
            &key,
            &PauseRecord {
                action,
                contract,
                reason,
                approvers,
                ledger: env.ledger().sequence(),
                timestamp: env.ledger().timestamp(),
            },
        );
        env.storage().persistent().extend_ttl(
            &key,
            PERSISTENT_TTL_THRESHOLD,
            PERSISTENT_TTL_BUMP,
        );
        env.storage().instance().set(&DataKey::HistoryCount, &(idx + 1));
    }

    fn bump(env: &Env) {
        env.storage()
            .instance()
            .extend_ttl(INSTANCE_TTL_THRESHOLD, INSTANCE_TTL_BUMP);
    }
}

#[cfg(test)]
mod test;
