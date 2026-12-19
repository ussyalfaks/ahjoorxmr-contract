#![cfg(test)]
extern crate std;

use soroban_sdk::{
    testutils::{Address as _, Events},
    Address, Env, String,
};

use crate::{AddressBookContract, AddressBookContractClient};

// ── Test helpers ──────────────────────────────────────────────────────────────

struct Setup<'a> {
    env: Env,
    client: AddressBookContractClient<'a>,
    admin: Address,
}

fn setup() -> Setup<'static> {
    let env = Env::default();
    env.mock_all_auths();
    let contract_id = env.register(AddressBookContract, ());
    let client = AddressBookContractClient::new(&env, &contract_id);
    let admin = Address::generate(&env);
    client.initialize(&admin);
    Setup { env, client, admin }
}

fn name(env: &Env, s: &str) -> String {
    String::from_str(env, s)
}

// ── Initialisation ────────────────────────────────────────────────────────────

#[test]
fn initialize_sets_admin() {
    let s = setup();
    assert_eq!(s.client.get_admin(), s.admin);
}

#[test]
#[should_panic(expected = "Error(Contract, #1)")]
fn initialize_twice_fails() {
    let s = setup();
    // Second call must panic with AlreadyInitialized (code 1).
    s.client.initialize(&s.admin);
}

#[test]
fn proposed_admin_is_none_on_fresh_contract() {
    let s = setup();
    assert_eq!(s.client.get_proposed_admin(), None);
}

// ── set_address ───────────────────────────────────────────────────────────────

#[test]
fn set_address_stores_and_retrieves() {
    let s = setup();
    let token_whitelist = Address::generate(&s.env);
    s.client.set_address(&s.admin, &name(&s.env, "token_whitelist"), &token_whitelist);
    assert_eq!(
        s.client.get_address(&name(&s.env, "token_whitelist")),
        Some(token_whitelist)
    );
}

#[test]
fn set_address_overwrites_existing_entry() {
    let s = setup();
    let addr1 = Address::generate(&s.env);
    let addr2 = Address::generate(&s.env);
    s.client.set_address(&s.admin, &name(&s.env, "refund"), &addr1);
    s.client.set_address(&s.admin, &name(&s.env, "refund"), &addr2);
    assert_eq!(s.client.get_address(&name(&s.env, "refund")), Some(addr2));
}

#[test]
#[should_panic(expected = "Error(Contract, #2)")]
fn set_address_non_admin_fails() {
    let s = setup();
    let stranger = Address::generate(&s.env);
    let addr = Address::generate(&s.env);
    // stranger is not admin — must panic with Unauthorized (code 2).
    s.client.set_address(&stranger, &name(&s.env, "foo"), &addr);
}

#[test]
#[should_panic(expected = "Error(Contract, #4)")]
fn set_address_empty_name_fails() {
    let s = setup();
    let addr = Address::generate(&s.env);
    s.client.set_address(&s.admin, &name(&s.env, ""), &addr);
}

#[test]
#[should_panic(expected = "Error(Contract, #4)")]
fn set_address_name_too_long_fails() {
    let s = setup();
    let addr = Address::generate(&s.env);
    // 65-byte name — one over the 64-byte cap.
    let long = String::from_str(
        &s.env,
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa_",
    );
    s.client.set_address(&s.admin, &long, &addr);
}

#[test]
fn set_address_name_at_max_length_succeeds() {
    let s = setup();
    let addr = Address::generate(&s.env);
    // Exactly 64 bytes.
    let max_name = String::from_str(
        &s.env,
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    );
    s.client.set_address(&s.admin, &max_name, &addr);
    assert_eq!(s.client.get_address(&max_name), Some(addr));
}

// ── remove_address ────────────────────────────────────────────────────────────

#[test]
fn remove_address_deletes_entry() {
    let s = setup();
    let addr = Address::generate(&s.env);
    s.client.set_address(&s.admin, &name(&s.env, "pause_registry"), &addr);
    s.client.remove_address(&s.admin, &name(&s.env, "pause_registry"));
    assert_eq!(s.client.get_address(&name(&s.env, "pause_registry")), None);
}

#[test]
fn remove_address_missing_name_is_idempotent() {
    // Removing a name that was never added should not panic.
    let s = setup();
    s.client.remove_address(&s.admin, &name(&s.env, "nonexistent"));
}

#[test]
#[should_panic(expected = "Error(Contract, #2)")]
fn remove_address_non_admin_fails() {
    let s = setup();
    let addr = Address::generate(&s.env);
    s.client.set_address(&s.admin, &name(&s.env, "foo"), &addr);
    let stranger = Address::generate(&s.env);
    s.client.remove_address(&stranger, &name(&s.env, "foo"));
}

// ── get_address / resolve ─────────────────────────────────────────────────────

#[test]
fn get_address_returns_none_for_missing_name() {
    let s = setup();
    assert_eq!(s.client.get_address(&name(&s.env, "unknown")), None);
}

#[test]
fn resolve_returns_address_for_known_name() {
    let s = setup();
    let addr = Address::generate(&s.env);
    s.client.set_address(&s.admin, &name(&s.env, "reputation_registry"), &addr);
    assert_eq!(s.client.resolve(&name(&s.env, "reputation_registry")), addr);
}

#[test]
#[should_panic(expected = "Error(Contract, #3)")]
fn resolve_missing_name_panics() {
    let s = setup();
    s.client.resolve(&name(&s.env, "not_registered"));
}

// ── Multiple entries ──────────────────────────────────────────────────────────

#[test]
fn multiple_entries_stored_independently() {
    let s = setup();
    let whitelist = Address::generate(&s.env);
    let reputation = Address::generate(&s.env);
    let refund = Address::generate(&s.env);

    s.client.set_address(&s.admin, &name(&s.env, "token_whitelist"), &whitelist);
    s.client.set_address(&s.admin, &name(&s.env, "reputation_registry"), &reputation);
    s.client.set_address(&s.admin, &name(&s.env, "refund_contract"), &refund);

    assert_eq!(s.client.resolve(&name(&s.env, "token_whitelist")), whitelist);
    assert_eq!(s.client.resolve(&name(&s.env, "reputation_registry")), reputation);
    assert_eq!(s.client.resolve(&name(&s.env, "refund_contract")), refund);
}

#[test]
fn removing_one_entry_leaves_others_intact() {
    let s = setup();
    let whitelist = Address::generate(&s.env);
    let reputation = Address::generate(&s.env);

    s.client.set_address(&s.admin, &name(&s.env, "token_whitelist"), &whitelist);
    s.client.set_address(&s.admin, &name(&s.env, "reputation_registry"), &reputation);

    s.client.remove_address(&s.admin, &name(&s.env, "token_whitelist"));

    assert_eq!(s.client.get_address(&name(&s.env, "token_whitelist")), None);
    assert_eq!(s.client.resolve(&name(&s.env, "reputation_registry")), reputation);
}

// ── Admin transfer ────────────────────────────────────────────────────────────

#[test]
fn propose_and_accept_admin_transfer() {
    let s = setup();
    let new_admin = Address::generate(&s.env);

    s.client.propose_admin(&s.admin, &new_admin);
    assert_eq!(s.client.get_proposed_admin(), Some(new_admin.clone()));

    s.client.accept_admin(&new_admin);
    assert_eq!(s.client.get_admin(), new_admin.clone());
    assert_eq!(s.client.get_proposed_admin(), None);
}

#[test]
#[should_panic(expected = "Error(Contract, #2)")]
fn old_admin_cannot_write_after_transfer() {
    let s = setup();
    let new_admin = Address::generate(&s.env);
    s.client.propose_admin(&s.admin, &new_admin);
    s.client.accept_admin(&new_admin);

    // The old admin is no longer authorised — must panic with Unauthorized.
    let addr = Address::generate(&s.env);
    s.client.set_address(&s.admin, &name(&s.env, "foo"), &addr);
}

#[test]
#[should_panic(expected = "Error(Contract, #2)")]
fn propose_admin_non_admin_fails() {
    let s = setup();
    let stranger = Address::generate(&s.env);
    let new_admin = Address::generate(&s.env);
    s.client.propose_admin(&stranger, &new_admin);
}

#[test]
#[should_panic(expected = "Error(Contract, #5)")]
fn accept_admin_without_proposal_fails() {
    let s = setup();
    let stranger = Address::generate(&s.env);
    s.client.accept_admin(&stranger);
}

#[test]
#[should_panic(expected = "Error(Contract, #5)")]
fn accept_admin_wrong_caller_fails() {
    let s = setup();
    let proposed = Address::generate(&s.env);
    let wrong = Address::generate(&s.env);
    s.client.propose_admin(&s.admin, &proposed);
    // `wrong` is not the proposed admin.
    s.client.accept_admin(&wrong);
}

#[test]
fn new_admin_can_set_entries_after_transfer() {
    let s = setup();
    let new_admin = Address::generate(&s.env);
    s.client.propose_admin(&s.admin, &new_admin);
    s.client.accept_admin(&new_admin);

    let addr = Address::generate(&s.env);
    s.client.set_address(&new_admin, &name(&s.env, "escrow"), &addr);
    assert_eq!(s.client.resolve(&name(&s.env, "escrow")), addr);
}

// ── Events ────────────────────────────────────────────────────────────────────

#[test]
fn set_address_emits_event() {
    let s = setup();
    let addr = Address::generate(&s.env);
    s.client.set_address(&s.admin, &name(&s.env, "token_whitelist"), &addr);

    // The last call (set_address) must produce exactly one event.
    let events = s.env.events().all();
    assert_eq!(events.len(), 1, "expected exactly 1 event from set_address");
}

#[test]
fn remove_address_emits_event() {
    let s = setup();
    let addr = Address::generate(&s.env);
    s.client.set_address(&s.admin, &name(&s.env, "foo"), &addr);

    // remove_address is the last call; it must produce exactly one event.
    s.client.remove_address(&s.admin, &name(&s.env, "foo"));
    let events = s.env.events().all();
    assert_eq!(events.len(), 1, "expected exactly 1 event from remove_address");
}

#[test]
fn admin_transfer_emits_events() {
    let s = setup();
    let new_admin = Address::generate(&s.env);

    // propose_admin emits one event (last call in its own check).
    s.client.propose_admin(&s.admin, &new_admin);
    assert_eq!(s.env.events().all().len(), 1, "expected 1 event from propose_admin");

    // accept_admin emits one event (last call).
    s.client.accept_admin(&new_admin);
    assert_eq!(s.env.events().all().len(), 1, "expected 1 event from accept_admin");
}

// ── Well-known protocol names ─────────────────────────────────────────────────

/// Smoke test using the canonical names the other contracts would publish.
#[test]
fn well_known_protocol_names_round_trip() {
    let s = setup();
    let names = [
        "token_whitelist",
        "reputation_registry",
        "refund_contract",
        "pause_registry",
        "escrow_contract",
        "rosca_contract",
        "payments_contract",
    ];

    for n in names.iter() {
        let addr = Address::generate(&s.env);
        s.client.set_address(&s.admin, &name(&s.env, n), &addr);
        assert_eq!(s.client.resolve(&name(&s.env, n)), addr, "failed for name: {n}");
    }
}
