# Subscriptions, Trials and Plan Changes in `ahjoor-payments`

> **Status:** Implemented in `contracts/ahjoor-payments/src/lib.rs`
> (`create_subscription`, `create_subscription_with_trial`, `charge_subscription`,
> `cancel_subscription`, `pause_subscription`, `resume_subscription`,
> `pause_subscription_v2`, `resume_subscription_v2`, `admin_resume_subscription`,
> `set_subscription_plan`, `change_subscription_plan`, `get_trial_remaining`)
> and tested in `contracts/ahjoor-payments/src/test.rs`,
> `contracts/ahjoor-payments/src/test_subscription_v2.rs` and
> `contracts/ahjoor-payments/src/test_subscription_seats.rs`.

---

## Overview

A subscription is a recurring pull-style payment from a subscriber to a merchant
for a fixed `amount` of a single `token`, charged once per `interval_seconds`.
The subscriber authorizes the relationship once, when the subscription is created.
After that, **anyone** may call `charge_subscription` once the interval has elapsed;
the contract moves the funds from the subscriber to the merchant in the same call.

Key characteristics:
- **Subscriber-created**: `create_subscription*` requires the subscriber's auth and the merchant must be approved (`require_merchant_approved`). The token must pass the allowlist.
- **Permissionless charging**: `charge_subscription` has no caller check; it is gated only by timing, pause state, and charge limits.
- **Optional trial**: the first charge can be deferred by a trial period.
- **Plan switching with proration**: a subscriber can move to another plan of the same merchant and token; unused time on the old plan becomes a one-time credit against the next charge.
- **Two pause generations**: a legacy subscriber-only pause (`pause_subscription` / `resume_subscription`) and a v2 pause with authority rules and a pause-count cap (`pause_subscription_v2` / `resume_subscription_v2`).

| Fact | Value |
| --- | --- |
| Subscription creation | `create_subscription` (no trial), `create_subscription_with_trial` (optional trial) |
| Charge | `charge_subscription` (callable by anyone) |
| Terminate | `cancel_subscription` (subscriber or merchant) |
| Pause, v1 | `pause_subscription`, `resume_subscription` (subscriber only, no count limit) |
| Pause, v2 | `pause_subscription_v2`, `resume_subscription_v2`, `admin_resume_subscription` |
| Plans | `set_subscription_plan` (admin), `get_subscription_plan`, `change_subscription_plan` (subscriber) |
| Read | `get_subscription`, `get_trial_remaining`, `get_subscription_plan` |
| Max pauses per subscription (v2) | `3` (`MAX_SUBSCRIPTION_PAUSES`) |
| Ledger time used for conversions | `5` seconds per ledger (`LEDGER_CLOSE_TIME_SECONDS`) |

---

## Subscription Record

Each subscription is stored as a `Subscription` struct keyed by its `u32` id
(returned by the create functions). The fields that matter for this doc:

| Field | Meaning |
| --- | --- |
| `amount`, `token` | Charge amount and token (fixed per subscription until a plan change) |
| `interval_seconds` | Minimum time between charges |
| `last_charged_at` | Timestamp of the last successful charge (`0` = never charged) |
| `max_charges` | Maximum number of charges; `0` = unlimited |
| `charges_count` | Charges made so far |
| `active` | `false` after cancellation |
| `paused`, `paused_at`, `pause_count` | Pause state (see [Pausing](#pausing-and-resuming)) |
| `trial_ends_at` | Timestamp when the trial ends; `0` = no trial |
| `pause_authority` | Who may use v2 pause (`Subscriber`, `Merchant` or `Both`) |
| `plan_id`, `next_due_ledger`, `pending_prorated_credit` | Plan-switch state (see [Plan Changes](#plan-changes-and-proration)) |

---

## Lifecycle

```
create_subscription[_with_trial]
        │
        ▼
  [trial?] ──► charge_subscription returns SubscriptionInTrial until trial_ends_at
        │
        ▼
charge_subscription (anyone, after each interval) ◄──┐
        │                                            │
        ├── pause_subscription[_v2] ─► paused ── resume_* / admin_resume ──┤
        ├── change_subscription_plan (subscriber) ─────────────────────────┤
        │                                            │
        ├── max_charges reached ─► charges stop (subscription not deactivated)
        └── cancel_subscription ─► active = false (terminal)
```

### Creation

- `create_subscription(subscriber, merchant, amount, token, interval_seconds, max_charges)`
  delegates to `create_subscription_with_trial` with no trial.
- `create_subscription_with_trial(..., trial_period_seconds: Option<u64>)` adds an optional trial.
- Validation: the contract must not be paused, `amount > 0`, `interval_seconds > 0`,
  the token must be allowed, and the merchant must be approved. Violations panic.
- The new subscription starts with `active = true`, `paused = false`, `charges_count = 0`,
  `last_charged_at = 0`, `pause_authority = Subscriber`, `pause_count = 0`, and no plan.
- The return value is the new subscription id. A `SubscriptionTrialStarted` event is
  emitted when a trial is set.

### Charging

`charge_subscription(subscription_id)` succeeds only when all of these hold:

1. The subscription is `active`.
2. It is not paused (`Error::SubscriptionPaused` otherwise).
3. `charges_count < max_charges` when `max_charges > 0`.
4. If nothing has been charged yet, the trial has ended (`Error::SubscriptionInTrial` otherwise).
5. If there has been a previous charge, `now >= last_charged_at + interval_seconds`.

On success the contract:
- Transfers `charge_amount` from the subscriber to the contract and then to the merchant,
  where `charge_amount` is `amount` minus any `pending_prorated_credit` (see below).
- Sets `last_charged_at = now`, increments `charges_count`, and recomputes `next_due_ledger`.
- Flushes any queued seat removals for the active plan.
- Emits `SubscriptionCharged`, plus `SubscriptionTrialEnded` on the first charge of a trialed subscription.

Charging is permissionless, so off-chain keepers or the merchant can run it. Nothing
charges automatically; a due subscription stays uncharged until someone calls this function.

### Cancellation

`cancel_subscription(caller, subscription_id)` may be called by the subscriber or the
merchant. It sets `active = false` and emits `SubscriptionCancelled`. Cancellation is
terminal: there is no reactivation entry point, and the record remains readable through
`get_subscription`. The contract does not refund anything on cancellation.

---

## Trials

A trial defers the first charge. Set it with `create_subscription_with_trial`:

- `trial_period_seconds = Some(n)` with `n > 0` sets `trial_ends_at = created_at + n`
  and emits `SubscriptionTrialStarted(id, trial_ends_at)`.
- `None` or `Some(0)` means no trial; the first charge is available immediately.
- Only the **first** charge is gated. Once `charges_count > 0`, the trial no longer
  affects charging.
- During the trial, `charge_subscription` panics with `Error::SubscriptionInTrial`.
  The trial ends at `trial_ends_at` and the first charge is then due, subject to the usual
  rule that the interval check does not apply before the first charge.
- `get_trial_remaining(subscription_id)` returns the seconds left in the trial, or `0`
  if there is no trial or it has already ended.

The trial does not change `next_due_ledger` or the interval logic for later charges.

---

## Pausing and Resuming

Two generations of pause exist. Both block charging while paused. Both are blocked
while the whole contract is paused.

### v1: `pause_subscription` / `resume_subscription`

| Aspect | Behaviour |
| --- | --- |
| Who may pause | The subscriber only |
| Who may resume | The subscriber only |
| Pause limit | None |
| Timestamp recorded | `paused_at` = ledger timestamp |
| Resume effect | `last_charged_at = now`, so the next charge is due one full interval after resume. Paused time does not count toward the interval. |
| `pause_count` | Not modified |

Pausing a cancelled subscription or one that is already paused panics.

### v2: `pause_subscription_v2` / `resume_subscription_v2`

v2 adds an authority check and a pause counter. It takes a `_reason_hash: BytesN<32>`
argument that is currently ignored (not stored).

| Aspect | Behaviour |
| --- | --- |
| Who may pause | Governed by `pause_authority`: `Subscriber` (default), `Merchant`, or `Both` |
| Who may resume | The subscriber or the merchant (any party, not limited by `pause_authority`) |
| Pause limit | `pause_count` may not exceed `MAX_SUBSCRIPTION_PAUSES` (3). A fourth pause panics with `Error::PauseCountExceeded`. |
| Timestamp recorded | `paused_at` = **ledger sequence** (not timestamp) |
| Resume effect | `next_due_ledger = current_sequence + ceil(interval_seconds / 5)`. Returns that ledger. |

Notes on v2:
- A pause by an unauthorized caller panics with `Error::UnauthorizedPause`. Because
  `create_subscription*` always sets `pause_authority = Subscriber`, the merchant cannot
  pause a new subscription until its authority is changed. No public function in
  `ahjoor-payments` currently sets `pause_authority`.
- Pausing an inactive or already paused subscription panics with `Invalid subscription state`.
- `admin_resume_subscription(admin, subscription_id)` lets the contract admin lift any v2
  pause and returns the new `next_due_ledger`. It uses the same reschedule as v2 resume.

### Interval after a v2 resume

`charge_subscription` checks the interval against `last_charged_at`, not `next_due_ledger`.
`resume_subscription_v2` and `admin_resume_subscription` update `next_due_ledger` but do
**not** touch `last_charged_at`. In practice, time spent paused under v2 still counts
toward the charge interval, unlike v1. Integrators should not assume that v2 resume pushes
the next charge out; check `last_charged_at + interval_seconds` if the exact next charge
time matters.

### Choosing a pause

| Need | Use |
| --- | --- |
| Subscriber-only pause, no limit, interval restarts on resume | v1 |
| Pause cap, authority check, ledger-based scheduling | v2 (today only the default `Subscriber` authority is reachable, because no public function sets `pause_authority`) |

---

## Plan Changes and Proration

Plans are merchant-defined templates managed by the contract admin.

- `set_subscription_plan(admin, plan_id, merchant, token, amount, interval_days, active, max_seats)`
  creates or overwrites a plan. `amount > 0` and `interval_days > 0` are required.
- `change_subscription_plan(subscription_id, new_plan_id)` moves an existing subscription
  to a new plan. Only the subscriber may call it.

Preconditions for a plan change:
- The subscription is `active` and **not paused** (`Error::SubscriptionPaused` otherwise).
- The new plan exists and is `active`.
- The new plan has the same `merchant` and `token` as the subscription.

### What the change does

1. Computes the **unused credit** on the current plan:
   - `days_remaining = (next_due_ledger - current_ledger) * 5 / 86_400`, or `0` if the due ledger has passed.
   - `credit = current_amount * days_remaining / max(1, current_interval_days)`, rounded down.
   - A non-positive credit is stored as `0`.
2. Sets `plan_id`, `amount` and `interval_seconds` to the new plan's values.
3. Sets `next_due_ledger = current_ledger + ceil(new_interval_seconds / 5)`.
4. Stores the credit in `pending_prorated_credit`.
5. Emits `SubscriptionPlanChanged(id, old_plan_id, new_plan_id, pending_prorated_credit)`.

Notes:
- A subscription with no prior plan emits `old_plan_id = 0`.
- Day arithmetic is coarse: time is converted through ledgers (5 seconds each) and
  then truncated to whole days, so credit can be slightly under the exact value.

### How the credit is applied

The credit is consumed by the **next** `charge_subscription`:
- If `pending_prorated_credit < amount`, the charge is `amount - credit`.
- If `pending_prorated_credit >= amount`, the charge is `0`; the excess credit is discarded.
- In both cases `pending_prorated_credit` is reset to `0`.
- Later charges bill the full new `amount`.

Example (from `test_change_subscription_plan_applies_to_next_billing_cycle`): a 100-token,
30-day plan is switched halfway through the period. The unused 15 days give a credit of
`100 * 15 / 30 = 50`. The next charge on the 250-token, 7-day plan is `250 - 50 = 200`,
and the one after is the full `250`.

---

## Seats

Plans with `max_seats > 0` support seats via `add_seat` and `remove_seat`, and
`is_seat_active` reads membership. `remove_seat` queues the removal, which takes effect
at the next charge (`flush_pending_seat_removals`). This is covered in
`test_subscription_seats.rs`.

---

## Key Storage

| Key | Contents |
| --- | --- |
| `DataKey::SubscriptionCounter` | Next subscription id (instance storage) |
| `DataKey::Subscription(id)` | `Subscription` record (persistent storage) |
| `DataKey3::SubscriptionPlan(plan_id)` | `SubscriptionPlan` record (persistent storage) |
| `DataKey3::PlanSeats(plan_id)`, `DataKey3::PlanPendingSeatRemoval(plan_id)` | Seat membership and queued removals |

---

## Events

| Event | Emitted by |
| --- | --- |
| `SubscriptionTrialStarted` | `create_subscription_with_trial` (when a trial is set) |
| `SubscriptionCharged` | `charge_subscription` |
| `SubscriptionTrialEnded` | `charge_subscription` (first charge of a trialed subscription) |
| `SubscriptionCancelled` | `cancel_subscription` |
| `SubscriptionPaused` | `pause_subscription` |
| `SubscriptionResumed` | `resume_subscription` |
| `SubscriptionPausedV2` | `pause_subscription_v2` |
| `SubscriptionResumedV2` | `resume_subscription_v2`, `admin_resume_subscription` |
| `SubscriptionPlanChanged` | `change_subscription_plan` |

---

## Related Docs

- [Failed Auto-Debit Retry Queue](payments-retry-queue.md) — retry handling for a different recurring pull model (`initiate_allowed_payment`).
- [Tipping](payments-tip-subscription.md) — the separate `TipSubscription` model.
