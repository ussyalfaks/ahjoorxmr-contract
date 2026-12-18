# Shared Fee Treasury in ahjoor-payments

## Overview

`ahjoor-payments` acts as the shared fee treasury for the protocol. Every time a payment is finalized the contract computes a protocol fee, forwards it to a configured **fee recipient** address, and emits a `FeeCollected` event. Integrators that need to split net proceeds across multiple addresses can pass a `split_recipients` list at payment-creation time, and the contract distributes those shares on settlement.

This document covers:

- How shares and fee rates are configured (`set_distribution` / `update_fee_recipient` / `update_fee_tiers`)
- How the contract distributes funds on settlement (`distribute`)
- How to preview what a payment will net each party (`preview_distribution`)
- The two-step admin transfer that secures custody of treasury configuration
- How the contract handles integer-division rounding dust

The relevant source files are `contracts/ahjoor-payments/src/lib.rs` and `contracts/ahjoor-payments/src/events.rs`.

---

## Configuring the fee and recipient (`set_distribution`)

There is no single entry point named `set_distribution`; distribution is configured through three admin-only functions that together define the full treasury setup.

### `initialize(admin, fee_recipient, fee_bps)`

One-time setup. Stores the admin, the initial fee recipient, the initial fee rate, and an empty fee-tier table.

- `fee_bps` must be `≤ 500` (5%). Passing a higher value panics with `"Fee cannot exceed 500 bps (5%)"`.
- Attempting to call a second time panics with `"Already initialized"`.

### `update_fee(admin, new_fee_bps)`

Changes the flat protocol fee rate.

```text
Signature: update_fee(env: Env, admin: Address, new_fee_bps: u32)
Auth:       admin.require_auth() + stored admin check
Constraint: new_fee_bps ≤ 500
Storage:    instance DataKey::FeeBps
```

Panics with `"Only admin can update fee"` if the caller does not match the stored admin, and with `"Fee cannot exceed 500 bps (5%)"` if the new rate is above the cap.

### `update_fee_recipient(admin, new_fee_recipient)`

Redirects all future protocol-fee transfers to a new address (for example, a multisig or a DAO treasury contract).

```text
Signature: update_fee_recipient(env: Env, admin: Address, new_fee_recipient: Address)
Auth:       admin.require_auth() + stored admin check
Storage:    instance DataKey::FeeRecipient
```

Panics with `"Only admin can update fee recipient"` on an unauthorized caller.

### `update_fee_tiers(admin, tiers)`

Replaces the volume-discount tier table. Tiers are applied at payment-settlement time based on the merchant's rolling payment volume over the last four ledger buckets. The highest tier whose `min_volume` is `≤` the merchant's rolling volume is used; if no tier matches the flat `FeeBps` default applies.

```text
Signature: update_fee_tiers(env: Env, admin: Address, tiers: Vec<FeeTier>)
Auth:       admin.require_auth() + stored admin check
Storage:    instance DataKey::FeeTiers
```

`FeeTier` fields:

| Field        | Type   | Meaning                                              |
|--------------|--------|------------------------------------------------------|
| `min_volume` | `i128` | Rolling volume (token units) at which tier activates |
| `fee_bps`    | `u32`  | Fee in basis points; must be `≤ 500`                 |

Validation rules:
- Each tier's `fee_bps` must be `≤ 500`.
- `min_volume` must be non-negative.
- Tiers must be **strictly ascending** by `min_volume`; passing a non-ascending list panics with `"fee tiers must be strictly ascending by min_volume"`.

**Example** — 1% default, dropping to 0.5% above 100 000 units, 0.25% above 1 000 000 units:

```json
[
  { "min_volume": 100000,  "fee_bps": 50  },
  { "min_volume": 1000000, "fee_bps": 25  }
]
```

---

## Distributing funds on settlement (`distribute`)

Distribution happens automatically inside `finalize_payment` (and its batch variant). No separate `distribute` call is needed; the steps below run atomically in the same transaction.

### Fee deduction

```text
raw_fee  = (payment_amount × effective_bps) / 10_000
fee      = clamp(raw_fee, token_min_fee, token_max_fee)
fee      = min(fee, payment_amount)   // never exceeds the payment
net      = payment_amount − fee
```

If `fee > 0` the contract transfers `fee` to `DataKey::FeeRecipient` and emits `FeeCollected`.

### Net-amount distribution

After the fee (and any sales-tax withholding) the remaining `net` is distributed:

**Single-merchant payment** (no `split_recipients`): the full `net` minus any rolling-reserve hold is transferred to the merchant.

**Multi-recipient payment** (`split_recipients` present): the contract iterates the `SplitRecipient` list and transfers each party's share:

```text
share_i = (net × bps_i) / 10_000
```

Shares must sum to exactly 10 000 bps. Any positive remainder from integer division is forwarded to the merchant as dust (see [Rounding](#rounding)).

`SplitRecipient` fields:

| Field       | Type      | Meaning                                   |
|-------------|-----------|-------------------------------------------|
| `recipient` | `Address` | Destination for this share                |
| `bps`       | `u32`     | Share in basis points (all must sum to 10 000) |

A `PaymentSplitCompleted` event is emitted after all split transfers complete, carrying a `Vec<SplitTransfer>` with the actual amounts sent.

---

## Previewing a distribution (`preview_distribution`)

There is no on-chain `preview_distribution` entry point. Because the fee formula is fully deterministic, integrators can compute the expected distribution off-chain (or in an off-chain SDK helper) with:

```text
effective_bps   = fee_bps_for_volume(merchant_rolling_volume)
raw_fee         = (amount × effective_bps) / 10_000
fee             = clamp(raw_fee, token_min_fee, token_max_fee)
fee             = min(fee, amount)
net             = amount − fee

// single merchant
payout_merchant = net − rolling_reserve_hold

// split recipients
payout_i        = (net × split_bps_i) / 10_000
dust            = net − Σ payout_i          // goes to merchant
```

The read-only getters needed to perform this calculation:

| Getter                               | Returns                                   |
|--------------------------------------|-------------------------------------------|
| `get_fee_bps()`                      | Flat fee rate in basis points             |
| `get_fee_tiers()`                    | Ordered `Vec<FeeTier>`                    |
| `get_token_fee_caps(token)`          | `Option<FeeCaps>` with `min_fee/max_fee`  |
| `get_merchant_fee_tier(merchant)`    | Effective bps for the merchant's volume   |
| `get_fee_recipient()`                | Current fee-recipient address             |

---

## Admin transfer

Admin rights over the treasury (fee rate, recipient, tiers) are transferred in two steps to prevent accidental or hostile custody loss.

### Step 1 — propose: `propose_admin_transfer(proposed_admin)`

Only the current admin may call this. It stores `proposed_admin` in `DataKey::ProposedAdmin` and emits `AdminTransferProposed { current_admin, proposed_admin }`.

```text
Signature: propose_admin_transfer(env: Env, proposed_admin: Address)
Auth:       current admin
Panics:     contract must not be paused
```

### Step 2 — accept: `accept_admin_role()`

Only the **proposed** admin may call this. The contract:

1. Authenticates `proposed_admin`.
2. Writes `proposed_admin` to `DataKey::Admin`.
3. Removes `DataKey::ProposedAdmin`.
4. Emits `AdminTransferred { old_admin, new_admin }`.

```text
Signature: accept_admin_role(env: Env)
Auth:       proposed admin
Panics:     "No admin transfer proposed" if no proposal is pending
```

The proposal has no built-in expiry. It remains pending until accepted or overwritten by a subsequent `propose_admin_transfer` call from the current admin.

### Read-only getters

- `get_admin()` — returns the current admin address.
- `get_proposed_admin()` — returns `Some(address)` while a proposal is pending, `None` otherwise.

---

## Rounding

The contract uses **integer (floor) division** throughout.

**Fee rounding:**

```text
fee = (amount × bps) / 10_000   // floor
```

A 100-unit payment at 30 bps yields `(100 × 30) / 10_000 = 0` — the fee floors to zero. The `token_min_fee` cap corrects this when a minimum is configured.

**Split-recipient rounding:**

```text
share_i = (net × bps_i) / 10_000   // floor for each recipient
dust    = net − Σ share_i           // always ≥ 0
```

Because each share is floored independently, `dust` can be 1–(`n`−1) token units for an `n`-way split. The contract forwards all dust to the merchant, so the merchant always receives at least their floored share plus any dust, never less. Dust from splits involving the fee recipient goes to the merchant, not to the fee recipient.

**Batch-settlement fee rounding:**

Batch settlements compute a fee per payee (`(gross_i × bps) / 10_000`) and then redistribute any per-payee dust so that the total fee collected equals `(Σ gross_i × bps) / 10_000`, preventing cumulative shortfalls on large batches.

---

## Public API summary

### Admin-only (require auth + stored admin check)

| Function                                        | Purpose                                      |
|-------------------------------------------------|----------------------------------------------|
| `initialize(admin, fee_recipient, fee_bps)`     | One-time setup                               |
| `update_fee(admin, new_fee_bps)`                | Change the flat fee rate (max 500 bps)       |
| `update_fee_recipient(admin, new_fee_recipient)`| Redirect fee transfers to a new address      |
| `update_fee_tiers(admin, tiers)`                | Replace the volume-discount tier table       |
| `set_token_fee_caps(admin, token, min, max)`    | Set absolute fee floor/ceiling for a token   |
| `propose_admin_transfer(proposed_admin)`        | Begin a two-step admin handover              |

### New-admin only

| Function            | Purpose                                 |
|---------------------|-----------------------------------------|
| `accept_admin_role()` | Complete the admin handover           |

### Read-only getters

| Function                              | Returns                                        |
|---------------------------------------|------------------------------------------------|
| `get_fee_bps()`                       | Current flat fee in basis points               |
| `get_fee_recipient()`                 | Current fee-recipient address                  |
| `get_fee_tiers()`                     | Current `Vec<FeeTier>`                         |
| `get_token_fee_caps(token)`           | `Option<FeeCaps>` for a token                  |
| `get_merchant_fee_tier(merchant)`     | Effective bps for the merchant's rolling volume|
| `get_admin()`                         | Current admin address                          |
| `get_proposed_admin()`                | Pending proposed admin, if any                 |

---

## Events

| Event                   | Fields                                                   | Emitted when                                      |
|-------------------------|----------------------------------------------------------|---------------------------------------------------|
| `FeeCollected`          | `payment_id, fee_amount, fee_recipient, token`           | Protocol fee transferred on payment finalization  |
| `PaymentSplitCompleted` | `payment_id, splits: Vec<SplitTransfer>`                 | Net proceeds distributed across split recipients  |
| `AdminTransferProposed` | `current_admin, proposed_admin`                          | `propose_admin_transfer` succeeds                 |
| `AdminTransferred`      | `old_admin, new_admin`                                   | `accept_admin_role` succeeds                      |

---

## Storage keys

All keys below live in **instance storage** (instance TTL is extended on every write).

| Key                       | Type            | Purpose                                      |
|---------------------------|-----------------|----------------------------------------------|
| `DataKey::FeeBps`         | `u32`           | Flat protocol fee rate in basis points       |
| `DataKey::FeeRecipient`   | `Address`       | Destination for protocol fee transfers       |
| `DataKey::FeeTiers`       | `Vec<FeeTier>`  | Volume-discount tier table                   |
| `DataKey::Admin`          | `Address`       | Current admin                                |
| `DataKey::ProposedAdmin`  | `Address`       | Pending admin transfer target (optional)     |
| `DataKey4::TokenFeeCaps`  | `FeeCaps`       | Per-token absolute fee floor/ceiling         |
