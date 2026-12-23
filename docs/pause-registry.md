# Protocol-Wide Emergency Pause Registry

## Overview

`ahjoor-pause-registry` is a single switch for the whole protocol. A guardian
multisig calls `pause_all` / `resume_all` on the registry, and every Ahjoor
contract that has been pointed at it via `set_pause_registry` consults the
registry from its own pause guard. An incident therefore needs one
transaction instead of one per contract.

The registry supports two kinds of pause:

- **Global pause** (`pause_all` / `resume_all`): halts every linked contract.
- **Scoped pause** (`pause_contract` / `resume_contract`): halts a single
  contract address and leaves the rest of the protocol running.

This document covers:

- Guardians and the pause / resume thresholds
- `pause_all`, `resume_all`, `confirm_pause` and automatic pause expiry
- Scoped pauses
- The pause history log
- How each contract consults the registry, which contracts integrate, and what
  stays callable while paused

The relevant source files are `contracts/ahjoor-pause-registry/src/lib.rs`
(the registry) and `contracts/ahjoor-common/src/pause_registry.rs` (the
client-side helper every integrating contract uses).

---

## Guardians and thresholds

The registry is controlled by a set of **guardians** — between 1 and
`MAX_GUARDIANS` (20) distinct addresses. There is no admin and no proposal
state: every guarded call takes an `approvers: Vec<Address>` list and lands in
a single transaction.

For each call, every approver must:

1. be a registered guardian (`NotGuardian` otherwise),
2. appear only once in the list (`DuplicateApprover` otherwise), and
3. authorize the call (`require_auth`).

There are two thresholds, so that pausing is fast in an emergency while
resuming needs broader agreement:

| Threshold          | Gates                                                                                     |
| ------------------ | ----------------------------------------------------------------------------------------- |
| `pause_threshold`  | `pause_all`, `pause_contract` / `pause_scoped`, `confirm_pause`                           |
| `resume_threshold` | `resume_all`, `resume_contract` / `resume_scoped`, `set_guardians`, `set_thresholds`, `set_max_pause_duration` |

Fewer approvers than the relevant threshold fails with `ThresholdNotMet`.

The invariant `1 <= pause_threshold <= resume_threshold <= guardians.len()`
always holds; any call that would break it fails with `InvalidThreshold`.

### `initialize(guardians, threshold)`

One-time setup. Stores the guardian set and sets **both** thresholds to
`threshold`. No maximum pause duration is configured. A second call fails with
`AlreadyInitialized`.

### `set_thresholds(approvers, pause_threshold, resume_threshold)`

Splits the thresholds for the current guardian set, e.g. 1-of-5 to pause and
4-of-5 to resume. Needs the current `resume_threshold`. Emits
`ThresholdsUpdated` (topic `thresholds_set`).

### `set_guardians(approvers, guardians, threshold)`

Rotates the guardian set. Needs the **current** set's `resume_threshold`.
Both thresholds are reset to `threshold`; call `set_thresholds` afterwards to
split them again. Emits `GuardiansUpdated` (topic `guardians_set`).

### `get_guardian_config()`

Returns `GuardianConfig { guardians, pause_threshold, resume_threshold }`.

---

## Global pause

### `pause_all(approvers, reason)`

Sets the global pause flag and records the current ledger timestamp as the
start of the pause. Fails with `AlreadyPaused` if a pause is already in force.
If a previous pause has lapsed (see [expiry](#automatic-pause-expiry)) but was
never settled, it is settled first — with its expiry event — and the new pause
starts from now. Emits `GlobalPaused { approvers, reason }` (topic
`pause_all`).

### `resume_all(approvers)`

Clears the global pause. Fails with `NotPaused` if no pause is in force
(including one that has already lapsed). Emits `GlobalResumed { approvers }`
(topic `resume_all`).

Contracts whose **own** local pause flag is set stay paused after
`resume_all`; the registry and the local flag are independent.

### `is_paused()`

`true` while a global pause is in force and has not lapsed.

---

## Automatic pause expiry

If the guardians lose access to their keys, a global pause could otherwise
last forever. A configurable maximum pause duration bounds it.

### `set_max_pause_duration(approvers, max_duration)`

Sets the maximum length of a global pause, in seconds. `0` (the default)
disables expiry. Needs `resume_threshold`. The value applies to a pause that
is already in force as well. Emits `MaxPauseDurationUpdated { max_duration }`
(topic `max_pause_set`).

### Expiry behaviour

- A pause expires at `paused_at + max_duration`, where `paused_at` is when it
  was set or last re-confirmed. `get_pause_expiry()` returns this timestamp, or
  `None` when not paused or no maximum is set.
- From that moment `is_paused()` returns `false` — no transaction is needed for
  linked contracts to start working again.
- `expire_pause()` is permissionless: anyone can call it after the deadline to
  clear the stored flag and emit `GlobalPauseExpired { paused_at, expired_at }`
  (topic `pause_expired`). Before the deadline, or with no maximum set, it
  fails with `PauseNotExpired`; with no pause it fails with `NotPaused`.
- `pause_all` on a lapsed pause settles the expiry (emitting the same event)
  before starting the new pause.

### `confirm_pause(approvers)`

Guardians re-confirm an active pause to keep the protocol paused beyond the
maximum duration. Needs `pause_threshold` (the same as pausing). Restarts the
expiry clock from the current timestamp and emits
`GlobalPauseConfirmed { approvers, expires_at }` (topic `pause_confirmed`).
A pause that has already lapsed cannot be re-confirmed (`NotPaused`); call
`pause_all` again instead.

Expiry applies to the global pause only. Scoped pauses last until
`resume_contract`.

---

## Scoped pause

| Function                                          | Threshold          | Notes                                              |
| ------------------------------------------------- | ------------------ | -------------------------------------------------- |
| `pause_contract(approvers, contract, reason)`     | `pause_threshold`  | `AlreadyPaused` if `contract` is already paused.   |
| `resume_contract(approvers, contract)`            | `resume_threshold` | `NotPaused` if `contract` is not paused.           |
| `pause_scoped` / `resume_scoped`                  | same               | Aliases of the two above.                          |
| `is_contract_paused(contract)` / `is_scoped_paused(contract)` | view   |                                                    |
| `get_contract_pause_reason(contract)`             | view               | `Some(reason)` while paused, `None` after resume.  |

Events: `ContractPaused { contract, approvers, reason }` (topic
`contract_paused`) and `ContractResumed { contract, approvers }` (topic
`contract_resumed`), with `contract` as an extra topic.

---

## Pause history

Every pause, resume, re-confirmation and expiry — global or scoped — is
appended to an on-chain log, so past incidents stay visible after the pause
is lifted.

```text
PauseRecord {
    action:    PauseAction,      // Pause | Resume | Confirm | Expire
    contract:  Option<Address>,  // None = global, Some(c) = scoped to c
    reason:    Option<String>,   // reason given with a pause; None otherwise
    approvers: Vec<Address>,     // approving guardians; empty for an expiry
    ledger:    u32,              // ledger sequence number
    timestamp: u64,              // ledger timestamp
}
```

- `get_pause_history_count()` — total number of entries.
- `get_pause_history(start, limit)` — up to `limit` entries starting at index
  `start`, oldest first. `limit` is capped at `MAX_HISTORY_PAGE` (50). A
  `start` at or past the end returns an empty list.

To page through: call with `start = 0, 50, 100, …` until fewer than `limit`
entries come back, or use `get_pause_history_count()` to jump to the most
recent page.

---

## How each contract consults the registry

Each integrating contract stores an optional registry address:

```text
set_pause_registry(admin, registry: Option<Address>)   // admin only; None detaches
get_pause_registry() -> Option<Address>
```

Its local pause guard checks its own pause flag first, then calls
`ahjoor_common::pause_registry::is_globally_paused(env, registry)`. That helper
returns `false` when no registry is set and otherwise makes two cross-contract
calls:

```text
registry.is_paused() || registry.is_contract_paused(current_contract_address)
```

So a contract is blocked by either a global pause or a scoped pause naming its
own address. Because the guard calls `is_paused()`, a lapsed global pause stops
blocking immediately, even before anyone calls `expire_pause`.

### Integrating contracts

| Contract                 | Guard                                                       | Failure while paused                         |
| ------------------------ | ----------------------------------------------------------- | -------------------------------------------- |
| `ahjoor-payments`        | `require_not_paused`                                        | panics `"Protocol is paused"`                |
| `ahjoor-escrow`          | `require_not_paused`                                        | `EscrowErrorExt4::ContractIsPaused`          |
| `ahjoor-refund`          | `require_not_paused`                                        | panics `"Protocol is paused"`                |
| `ahjoor-rosca`           | `internals::check_not_paused`, `sealed_require_not_paused`  | `Error::ContractPaused` / `"Contract is paused"` |
| `ahjoor-token-whitelist` | `require_not_globally_paused`                               | `Error::ProtocolPaused`                      |

`ahjoor-token-whitelist` also exposes `is_globally_paused()` as a public view.

A contract that has never called `set_pause_registry` (or set it back to
`None`) ignores the registry entirely.

### What stays callable while paused

The registry only blocks entry points that run the contract's pause guard —
broadly, the state-changing user and admin operations (creating and settling
payments, escrows, refunds, contributions, proposals, configuration setters,
and so on). The following stay callable:

- **Read-only views** (`get_*`, `is_*`, quotes and previews) in every contract.
- **`set_pause_registry` / `get_pause_registry`**, so an admin can detach a
  misbehaving or compromised registry.
- **Each contract's local pause controls** — `pause_contract` /
  `resume_contract` in payments, escrow, refund and rosca, plus `pause_group` /
  `resume_group` in rosca — so local and global pauses can be managed
  independently.
- **Any other entry point that does not call the guard.** Coverage is decided
  per function in each contract (for example, escrow's admin `withdraw_fees`
  is not guarded). Check the function body for `require_not_paused` /
  `check_not_paused` / `require_not_globally_paused` when it matters.

The registry itself is never paused: all of its functions stay callable
during an incident.

---

## Events summary

| Event                    | Topic              | Emitted by                                  |
| ------------------------ | ------------------ | ------------------------------------------- |
| `GlobalPaused`           | `pause_all`        | `pause_all`                                 |
| `GlobalResumed`          | `resume_all`       | `resume_all`                                |
| `GlobalPauseConfirmed`   | `pause_confirmed`  | `confirm_pause`                             |
| `GlobalPauseExpired`     | `pause_expired`    | `expire_pause`, or `pause_all` on a lapsed pause |
| `MaxPauseDurationUpdated`| `max_pause_set`    | `set_max_pause_duration`                    |
| `ContractPaused`         | `contract_paused`  | `pause_contract` / `pause_scoped`           |
| `ContractResumed`        | `contract_resumed` | `resume_contract` / `resume_scoped`         |
| `GuardiansUpdated`       | `guardians_set`    | `set_guardians`                             |
| `ThresholdsUpdated`      | `thresholds_set`   | `set_thresholds`                            |

## Errors

| Code | Error                 | Meaning                                                              |
| ---- | --------------------- | -------------------------------------------------------------------- |
| 1    | `AlreadyInitialized`  | `initialize` called twice.                                           |
| 2    | `NotInitialized`      | Registry has not been initialized.                                   |
| 3    | `InvalidThreshold`    | Thresholds break `1 <= pause <= resume <= guardians`.                |
| 4    | `InvalidGuardians`    | Guardian set empty, larger than 20, or contains duplicates.          |
| 5    | `NotGuardian`         | An approver is not a registered guardian.                            |
| 6    | `DuplicateApprover`   | The same approver was listed twice.                                  |
| 7    | `ThresholdNotMet`     | Fewer approvers than the threshold for this action.                  |
| 8    | `AlreadyPaused`       | Global or scoped pause already in force.                             |
| 9    | `NotPaused`           | No (unexpired) pause to resume, confirm or expire.                   |
| 10   | `PauseNotExpired`     | `expire_pause` before the deadline, or no maximum duration is set.   |
