# Linked Parent-Child Escrows (Multi-Phase Projects) in `ahjoor-escrow`

This document explains how a multi-phase project is modelled in `ahjoor-escrow` as a parent escrow with linked child escrows, how the links are created and read back, and how the status of the children rolls up into a single project status.

---

## 1. Overview

A multi-phase project is represented by:

- **One parent escrow.** It is an ordinary escrow created with `create_escrow`. The parent is a container for the project; it holds no special state, and its own `EscrowStatus` is not used when computing the project status.
- **One child escrow per phase.** Each phase is an ordinary escrow with its own buyer, seller, arbiter, amount, deadline and lifecycle. Each child is linked to the parent at creation time.

Linking does not change how a child works. Funding, release, disputes, refunds and every other flow behave exactly as they do for a standalone escrow (this is covered by `test_child_lifecycle_unaffected_by_parent_link`). The link only adds two read paths:

| Function | Purpose |
|---|---|
| `get_child_escrows(parent_escrow_id, offset, limit)` | Paginated list of child escrow IDs for a parent. |
| `get_project_status(parent_escrow_id)` | Aggregate `ProjectStatus` derived from all of the parent's children. |

---

## 2. Linking a Child to a Parent

### 2.1 Creation-Time Link

A child is linked by passing the parent's ID in the `parent_escrow_id` field of `EscrowFeatureOpts` to `create_escrow_with_features`:

```rust
pub fn create_escrow_with_features(
    env: Env,
    buyer: Address,
    seller: Address,
    arbiter: Address,
    amount: i128,
    token: Address,
    deadline: u64,
    metadata_hash: Option<BytesN<32>>,
    features: EscrowFeatureOpts, // features.parent_escrow_id = Some(parent_id)
) -> u32
```

### 2.2 Rules

1. **The parent must already exist.** If `parent_escrow_id` does not refer to a stored escrow, creation fails with `EscrowErrorExt5::ParentEscrowNotFound` (error code `3`). Create the parent first, then its children.
2. **Links are fixed at creation.** The contract exposes no function to attach an existing escrow to a parent, detach it, or move it to a different parent.
3. **Children are indexed in creation order.** Each successful link appends the child's ID to the parent's child list, so `get_child_escrows` returns IDs in the order the children were created.
4. **The parent is not a participant in the children.** Linking does not require the parent's buyer, seller or arbiter to match the children's, and does not move any funds between escrows.
5. **Child-to-parent lookup is internal.** The contract records each child's parent, but there is no public getter for it. Clients that need the parent of a child should record it off-chain when creating the child.

---

## 3. Reading the Children

`get_child_escrows` returns the slice `[offset, offset + limit)` of the parent's child list.

- An `offset` past the end returns an empty list rather than failing.
- `limit` is clamped to the number of remaining children, so `u32::MAX` is a safe way to fetch everything when the list is small.
- A parent with no children, or an unknown parent ID, returns an empty list.

Page through a long list by advancing `offset` by `limit` until a page comes back shorter than `limit` (or empty).

---

## 4. Project Status Rollup

`get_project_status` reads the current status of every child and returns the first matching value from the table below. Rules are evaluated top to bottom.

| Priority | `ProjectStatus` | Condition on the children |
|---|---|---|
| 1 | `HasDispute` | At least one child is `Disputed` or `PartiallyDisputed`. |
| 2 | `HasAbandoned` | At least one child is `Abandoned` (buyer never funded). |
| 3 | `InProgress` | At least one child is in any other, non-terminal status (for example `Active`, `PartiallyReleased`, `AwaitingInspection`, `CoolingOff`). |
| 4 | `AllReleased` | Every child is `Released` or `Resolved`. |
| 5 | `AllRefunded` | Every child is `Refunded`. |
| 6 | `Mixed` | All children are terminal, but they do not all fall into one of the cases above (for example some `Released` and some `Refunded`). |

A parent with no children returns `InProgress`.

Two consequences follow from the priority order:

- A single dispute anywhere in the project makes the whole project `HasDispute`, even if other phases are already released.
- A project is only `AllReleased` or `AllRefunded` once every phase has reached a terminal status. Until then, it is `InProgress` (or `HasDispute` / `HasAbandoned`).

The status is computed on every call from the children's current state. Nothing is cached, so the value changes as soon as a child changes.

---

## 5. Worked Example: Three-Phase Project

A client engages a seller for a three-phase project: **Design** (1,000), **Build** (2,000) and **Launch** (3,000). The buyer holds a single parent escrow that tracks the whole engagement, and one child escrow per phase.

### 5.1 Create the Parent and the Phases

```rust
// Parent escrow: the project container.
let parent_id = client.create_escrow(
    &buyer, &seller, &arbiter,
    &6_000, &token, &deadline,
    &None, &Vec::new(&env), &false, &0u32,
);

// Phase 1: Design
let design_id = client.create_escrow_with_features(
    &buyer, &seller, &arbiter,
    &1_000, &token, &deadline, &None,
    &EscrowFeatureOpts {
        min_funding_threshold: None,
        parent_escrow_id: Some(parent_id),
        creation_bond: None,
        funding_deadline_ledgers: None,
    },
);

// Phase 2: Build
let build_id = client.create_escrow_with_features(
    &buyer, &seller, &arbiter,
    &2_000, &token, &deadline, &None,
    &EscrowFeatureOpts {
        min_funding_threshold: None,
        parent_escrow_id: Some(parent_id),
        creation_bond: None,
        funding_deadline_ledgers: None,
    },
);

// Phase 3: Launch
let launch_id = client.create_escrow_with_features(
    &buyer, &seller, &arbiter,
    &3_000, &token, &deadline, &None,
    &EscrowFeatureOpts {
        min_funding_threshold: None,
        parent_escrow_id: Some(parent_id),
        creation_bond: None,
        funding_deadline_ledgers: None,
    },
);
```

### 5.2 Read the Phases

```rust
let children = client.get_child_escrows(&parent_id, &0, &10);
// [design_id, build_id, launch_id]
```

### 5.3 Watch the Status Roll Up

| Step | Design | Build | Launch | `get_project_status(parent_id)` |
|---|---|---|---|---|
| 0. Just created | Active | Active | Active | `InProgress` |
| 1. Design released | Released | Active | Active | `InProgress` |
| 2. Build released | Released | Released | Active | `InProgress` |
| 3. Launch disputed | Released | Released | Disputed | `HasDispute` |
| 4. Dispute resolved in seller's favour | Released | Released | Resolved | `AllReleased` |

Alternative ending for step 4: if the dispute is resolved in the buyer's favour and the Launch funds are refunded, the project becomes `Mixed` (two phases released, one refunded). If all three phases are refunded instead, it becomes `AllRefunded`.

Note how the project stays `InProgress` after step 1 and step 2 even though some phases are already paid: the project is only complete once every phase is terminal.

---

## 6. Limitations

- **No re-parenting.** A child's parent is set once at creation. To change the structure, create new children and leave the old ones as they are.
- **No parent-side actions.** The parent escrow's own lifecycle (funding, release, dispute) is independent of its children. Each phase must be settled through its own escrow.
- **No stored project status.** `ProjectStatus` is derived on each call. Off-chain indexers that need a history of project status should track the child escrows' status changes.
