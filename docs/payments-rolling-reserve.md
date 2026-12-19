# Rolling Reserve on Merchant Settlements in ahjoor-payments

> **Status:** Implemented in `contracts/ahjoor-payments/src/lib.rs`
> (`set_rolling_reserve`, `get_rolling_reserve`, `get_rolling_reserve_buckets`,
> `get_rolling_reserve_balance`, `get_releasable_rolling_reserve`,
> `release_rolling_reserve`, `refund_settled_payment`,
> `get_rolling_reserve_drawdowns`). Events are defined in
> `contracts/ahjoor-payments/src/events.rs`. Test coverage lives in
> `contracts/ahjoor-payments/src/test_rolling_reserve.rs`.

---

## Overview

A rolling reserve holds back a share of each settlement paid to a merchant and
returns it after a fixed number of ledgers. The held funds stay on the contract
and act as a buffer for refunds, so a merchant who has already withdrawn their
balance can still refund a customer.

| Fact | Value |
|---|---|
| Contract | `ahjoor-payments` |
| Configuration entry point | `set_rolling_reserve(merchant, bps, hold_ledgers)` (admin only) |
| Release entry point | `release_rolling_reserve(merchant, token)` (anyone may call) |
| Refund entry point | `refund_settled_payment(merchant, payment_id, amount)` (merchant) |
| Config storage key | `DataKey3::RollingReserveConfig(merchant)` |
| Bucket storage key | `DataKey3::RollingReserveBuckets(merchant)` |
| Drawdown storage key | `DataKey3::RollingReserveDrawdowns(merchant)` |
| Max reserve share | `bps <= 10_000` (100%) |
| Hold period unit | Ledgers (`hold_ledgers` must be `> 0` when `bps > 0`) |

---

## Concepts

- **Reserve share (`bps`)** — the percentage, in basis points, of each
  settlement's net amount that is held. `1_000` means 10%.
- **Hold period (`hold_ledgers`)** — how many ledgers each held amount waits
  before it can be released. A ledger closes roughly every few seconds on
  Stellar, so a hold of `17_280` ledgers is about one day.
- **Bucket** — one held amount from one settlement:
  `ReserveBucket { token, amount, held_at_ledger, release_ledger }`, where
  `release_ledger = held_at_ledger + hold_ledgers`.
- **Drawdown** — a record that a refund was paid out of the reserve, not out of
  the merchant's own balance: `ReserveDrawdown { payment_id, token, amount, ledger }`.

---

## Configuration

### Set or clear the reserve — `set_rolling_reserve`

```rust
pub fn set_rolling_reserve(env: Env, merchant: Address, bps: u32, hold_ledgers: u32)
```

**Authentication:** the contract admin.

**Validation:**
- `bps > 10_000` → `Error::InvalidRollingReserveConfig` (80).
- `bps > 0` and `hold_ledgers == 0` → `Error::InvalidRollingReserveConfig` (80).

**Behaviour:**
- `bps > 0` stores `RollingReserveConfig { bps, hold_ledgers }` for the merchant.
  The config applies to settlements from that point on.
- `bps == 0` removes the config. No new holds are taken, but buckets already
  held still release on their own schedule.

Configuration changes do not touch buckets that already exist.

**Events emitted:** `RollingReserveSet { merchant, bps, hold_ledgers }`.

---

## How a settlement is held

Holds are taken when a payment settles: at `complete_payment`, at
`settle_merchant_payments` (batch settlement), and when a dispute is released to
the merchant. The hold is calculated on the **net amount after protocol fees**:

```text
hold = net_amount * bps / 10_000
merchant receives: net_amount - hold
contract keeps:    hold (as a new bucket)
```

If the hold rounds down to zero, no bucket is created. A merchant without a
config is never held back.

Each hold emits `RollingReserveHeld { merchant, token, amount, release_ledger }`.

---

## Bucket timeline example

Assume the merchant is configured with `bps = 1_000` (10%) and
`hold_ledgers = 100`. To keep the numbers simple, no protocol fee is charged, so
the net amount equals the payment amount.

| Ledger | Event | Merchant wallet | Contract holds (reserve) | Buckets |
|---|---|---|---|---|
| 500 | Payment A (1,000) settles | +900 → 900 | 100 | A: 100, held 500, releases at 600 |
| 550 | Payment B (2,000) settles | +1,800 → 2,700 | 300 | A: 100 (release 600), B: 200 (release 650) |
| 600 | `release_rolling_reserve` | +100 → 2,800 | 200 | B: 200 (release 650) |
| 650 | `release_rolling_reserve` | +200 → 3,000 | 0 | none |

Notes on the timeline:

- At ledger 500 the merchant can withdraw at most 900, not 1,000. The
  remaining 100 is not due yet.
- `release_rolling_reserve` pays only buckets whose `release_ledger <= current
  ledger`. Calling it at ledger 599 returns `0`, and calling it again after
  ledger 600 returns `100`.
- Each release is paid to the merchant's **active** payout address. If a payout
  address change is pending, the old address keeps receiving releases until the
  change is applied.
- Buckets release independently. Bucket B stays held after A is paid.

Use `get_rolling_reserve_buckets(merchant)` to see each open bucket and
`get_releasable_rolling_reserve(merchant, token)` to see how much is due now.
`get_rolling_reserve_balance(merchant, token)` returns the total held, due or
not.

---

## Refunds and drawdowns

A merchant refunds a settled payment with `refund_settled_payment(merchant,
payment_id, amount)`. The refund is paid in this order:

1. **From the merchant's own token balance**, up to the requested amount.
2. **From the reserve**, for any shortfall. Reserve buckets are drawn oldest
   first, whether or not they have matured. Every drawn amount is recorded as a
   `ReserveDrawdown` against the refunded `payment_id` and emits
   `RollingReserveDrawn`.

Continuing the example above, suppose at ledger 560 the merchant has withdrawn
its wallet balance down to 0 and a customer is refunded 150 on payment A:

| Step | Result |
|---|---|
| Merchant wallet covers | 0 (balance is empty) |
| Reserve covers | 150, drawn from A (100) and then B (50) |
| Customer receives | 150 |
| Buckets after refund | B: 150 (release 650) |
| Drawdown recorded | `{ payment_id: A, token, amount: 150, ledger: 560 }` |

Things to know:

- A refund that draws from the reserve **reduces the bucket that would have
  released to the merchant**. In the example, the merchant gets 150 at ledger
  650, not 200.
- A drawdown can use buckets that have not matured yet. The merchant does not
  need to wait for the hold period to refund a customer.
- If the merchant's balance plus the reserve in that token cannot cover the
  refund, the call fails with `Error::InsufficientRollingReserve` (81). Nothing
  moves, and no drawdown is recorded.
- A refund only goes through `refund_settled_payment` if the payment is
  `Completed`, settled, and not a split payment. Otherwise it fails with
  `Error::PaymentNotSettled`.
- `get_rolling_reserve_drawdowns(merchant)` lists every drawdown, oldest first.
  Use it to reconcile which refunds were funded by the reserve.

---

## Disputes

Disputes use a different money path from merchant refunds.

- **Dispute before settlement.** The payment is still held in escrow in full,
  and no reserve bucket exists yet. A customer-favoured resolution
  (`resolve_dispute(payment_id, false)`) pays the customer from escrow. No
  drawdown is recorded.
- **Dispute released to the merchant.** `resolve_dispute(payment_id, true)`
  marks the payment `Completed` but not yet settled. The hold is taken when
  `settle_merchant_payments` settles it, the same as any batch settlement.
- **Customer-favoured resolution.** `resolve_dispute(payment_id, false)` pays
  the customer from the contract's escrow balance, with any shortfall covered
  by slashing merchant collateral where that applies. It never draws from the
  rolling reserve and records no `ReserveDrawdown`.

So reserve drawdowns come only from `refund_settled_payment`. A merchant who
refunds a settled payment outside a dispute is the only case that uses the
reserve.

> [!NOTE]
> Holding a reserve does not guarantee a refund will succeed. The reserve only
> covers refunds issued through `refund_settled_payment` while buckets remain.
> Once buckets are released or drawn down, they no longer cover future refunds.

---

## Release

### `release_rolling_reserve`

```rust
pub fn release_rolling_reserve(env: Env, merchant: Address, token: Address) -> i128
```

**Authentication:** none. Anyone may call it, because it always pays the
merchant's payout address.

**Behaviour:**
- Pays every `token` bucket with `release_ledger <= current ledger` to the
  merchant's active payout address.
- Leaves other tokens and buckets that are not yet due in place.
- Returns the amount released. Returns `0` when nothing is due, which is not an
  error.
- Is blocked while the contract is paused.

**Events emitted:** `RollingReserveReleased { merchant, token, amount }`, only
when the amount is non-zero.

---

## Events

| Event | Emitted by | Fields |
|---|---|---|
| `RollingReserveSet` | `set_rolling_reserve` | `merchant`, `bps`, `hold_ledgers` |
| `RollingReserveHeld` | Settlement with an active reserve | `merchant`, `token`, `amount`, `release_ledger` |
| `RollingReserveReleased` | `release_rolling_reserve` | `merchant`, `token`, `amount` |
| `RollingReserveDrawn` | `refund_settled_payment` (reserve shortfall) | `merchant`, `payment_id`, `token`, `amount` |

---

## Error Cases

| Code | Name | Raised by | Description |
|---|---|---|---|
| 80 | `InvalidRollingReserveConfig` | `set_rolling_reserve` | `bps > 10_000`, or `bps > 0` with `hold_ledgers == 0`. |
| 81 | `InsufficientRollingReserve` | `refund_settled_payment` | Merchant balance plus reserve cannot cover the refund. |
| 82 | `PaymentNotSettled` | `refund_settled_payment` | The payment is not `Completed` and settled, or it is a split payment. |

---

## Function Reference

| Function | Caller | Purpose |
|---|---|---|
| `set_rolling_reserve(merchant, bps, hold_ledgers)` | Admin | Sets or clears a merchant's reserve share and hold period. |
| `get_rolling_reserve(merchant)` | Anyone | Returns the merchant's `RollingReserveConfig`, or `None`. |
| `get_rolling_reserve_buckets(merchant)` | Anyone | Returns every open bucket, oldest first. |
| `get_rolling_reserve_balance(merchant, token)` | Anyone | Returns the total held in `token`, due or not. |
| `get_releasable_rolling_reserve(merchant, token)` | Anyone | Returns the amount in `token` that is due now. |
| `release_rolling_reserve(merchant, token)` | Anyone | Pays out the due buckets in `token` to the payout address. |
| `refund_settled_payment(merchant, payment_id, amount)` | Merchant | Refunds a settled payment, drawing on the reserve for any shortfall. |
| `get_rolling_reserve_drawdowns(merchant)` | Anyone | Returns every reserve-funded refund, oldest first. |

---

## Storage Reference

| Key | Storage | Data |
|---|---|---|
| `DataKey3::RollingReserveConfig(merchant)` | Persistent | `RollingReserveConfig { bps: u32, hold_ledgers: u32 }` |
| `DataKey3::RollingReserveBuckets(merchant)` | Persistent | `Vec<ReserveBucket>`, oldest first |
| `DataKey3::RollingReserveDrawdowns(merchant)` | Persistent | `Vec<ReserveDrawdown>`, oldest first |
