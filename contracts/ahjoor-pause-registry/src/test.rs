extern crate std;

use super::*;
use soroban_sdk::{
    testutils::{Address as _, Events, Ledger},
    vec, Env, IntoVal, String, Symbol, Val,
};

fn setup(env: &Env, threshold: u32) -> (PauseRegistryContractClient<'static>, Vec<Address>) {
    let id = env.register(PauseRegistryContract, ());
    let client = PauseRegistryContractClient::new(env, &id);
    let guardians = vec![
        env,
        Address::generate(env),
        Address::generate(env),
        Address::generate(env),
    ];
    client.initialize(&guardians, &threshold);
    (client, guardians)
}

fn reason(env: &Env) -> String {
    String::from_str(env, "incident")
}

#[test]
fn pause_and_resume_with_quorum() {
    let env = Env::default();
    env.mock_all_auths();
    let (c, g) = setup(&env, 2);
    assert!(!c.is_paused());
    let approvers = vec![&env, g.get(0).unwrap(), g.get(1).unwrap()];
    c.pause_all(&approvers, &reason(&env));
    // `env.auths()` reflects only the most recent top-level invocation, so
    // check it before calling anything else.
    assert_eq!(env.auths().len(), 2);
    assert!(c.is_paused());
    c.resume_all(&approvers);
    assert!(!c.is_paused());
}

#[test]
fn below_threshold_rejected() {
    let env = Env::default();
    env.mock_all_auths();
    let (c, g) = setup(&env, 2);
    let r = c.try_pause_all(&vec![&env, g.get(0).unwrap()], &reason(&env));
    assert_eq!(r, Err(Ok(PauseRegistryError::ThresholdNotMet.into())));
}

#[test]
fn non_guardian_rejected() {
    let env = Env::default();
    env.mock_all_auths();
    let (c, g) = setup(&env, 1);
    let r = c.try_pause_all(&vec![&env, g.get(0).unwrap(), Address::generate(&env)], &reason(&env));
    assert_eq!(r, Err(Ok(PauseRegistryError::NotGuardian.into())));
}

#[test]
fn duplicate_approver_rejected() {
    let env = Env::default();
    env.mock_all_auths();
    let (c, g) = setup(&env, 2);
    let a = g.get(0).unwrap();
    let r = c.try_pause_all(&vec![&env, a.clone(), a], &reason(&env));
    assert_eq!(r, Err(Ok(PauseRegistryError::DuplicateApprover.into())));
}

#[test]
fn missing_auth_rejected() {
    let env = Env::default();
    let (c, g) = setup(&env, 1);
    assert!(c.try_pause_all(&vec![&env, g.get(0).unwrap()], &reason(&env)).is_err());
    assert!(!c.is_paused());
}

#[test]
fn double_pause_and_resume_when_not_paused_rejected() {
    let env = Env::default();
    env.mock_all_auths();
    let (c, g) = setup(&env, 1);
    let a = vec![&env, g.get(0).unwrap()];
    assert_eq!(c.try_resume_all(&a), Err(Ok(PauseRegistryError::NotPaused.into())));
    c.pause_all(&a, &reason(&env));
    assert_eq!(c.try_pause_all(&a, &reason(&env)), Err(Ok(PauseRegistryError::AlreadyPaused.into())));
}

#[test]
fn invalid_init_rejected() {
    let env = Env::default();
    let id = env.register(PauseRegistryContract, ());
    let c = PauseRegistryContractClient::new(&env, &id);
    let g = Address::generate(&env);
    assert_eq!(
        c.try_initialize(&vec![&env, g.clone()], &2),
        Err(Ok(PauseRegistryError::InvalidThreshold.into()))
    );
    assert_eq!(
        c.try_initialize(&vec![&env, g.clone(), g.clone()], &1),
        Err(Ok(PauseRegistryError::InvalidGuardians.into()))
    );
    c.initialize(&vec![&env, g.clone()], &1);
    assert_eq!(
        c.try_initialize(&vec![&env, g], &1),
        Err(Ok(PauseRegistryError::AlreadyInitialized.into()))
    );
}

#[test]
fn rotate_guardians() {
    let env = Env::default();
    env.mock_all_auths();
    let (c, g) = setup(&env, 1);
    let new_g = Address::generate(&env);
    c.set_guardians(&vec![&env, g.get(0).unwrap()], &vec![&env, new_g.clone()], &1);
    assert_eq!(c.get_guardian_config().guardians, vec![&env, new_g.clone()]);
    let r = c.try_pause_all(&vec![&env, g.get(0).unwrap()], &reason(&env));
    assert_eq!(r, Err(Ok(PauseRegistryError::NotGuardian.into())));
    c.pause_all(&vec![&env, new_g], &reason(&env));
    assert!(c.is_paused());
}

#[test]
fn pause_and_resume_single_contract_with_quorum() {
    let env = Env::default();
    env.mock_all_auths();
    let (c, g) = setup(&env, 2);
    let approvers = vec![&env, g.get(0).unwrap(), g.get(1).unwrap()];
    let target = Address::generate(&env);
    let other = Address::generate(&env);

    c.pause_contract(&approvers, &target, &reason(&env));
    assert!(c.is_contract_paused(&target));
    assert!(c.is_scoped_paused(&target));
    assert!(!c.is_contract_paused(&other));
    assert!(!c.is_paused());
    assert_eq!(c.get_contract_pause_reason(&target), Some(reason(&env)));

    c.resume_contract(&approvers, &target);
    assert!(!c.is_contract_paused(&target));
    assert_eq!(c.get_contract_pause_reason(&target), None);
    assert_eq!(
        c.try_resume_contract(&approvers, &target),
        Err(Ok(PauseRegistryError::NotPaused.into()))
    );
}

#[test]
fn scoped_pause_uses_same_quorum_rules() {
    let env = Env::default();
    env.mock_all_auths();
    let (c, g) = setup(&env, 2);
    let target = Address::generate(&env);
    let one = vec![&env, g.get(0).unwrap()];

    assert_eq!(
        c.try_pause_contract(&one, &target, &reason(&env)),
        Err(Ok(PauseRegistryError::ThresholdNotMet.into()))
    );
    assert_eq!(
        c.try_pause_contract(
            &vec![&env, g.get(0).unwrap(), Address::generate(&env)],
            &target,
            &reason(&env)
        ),
        Err(Ok(PauseRegistryError::NotGuardian.into()))
    );
    let a = g.get(0).unwrap();
    assert_eq!(
        c.try_pause_contract(&vec![&env, a.clone(), a], &target, &reason(&env)),
        Err(Ok(PauseRegistryError::DuplicateApprover.into()))
    );
    assert!(!c.is_contract_paused(&target));

    let approvers = vec![&env, g.get(0).unwrap(), g.get(1).unwrap()];
    c.pause_contract(&approvers, &target, &reason(&env));
    assert_eq!(
        c.try_pause_contract(&approvers, &target, &reason(&env)),
        Err(Ok(PauseRegistryError::AlreadyPaused.into()))
    );
    assert_eq!(
        c.try_resume_contract(&one, &target),
        Err(Ok(PauseRegistryError::ThresholdNotMet.into()))
    );
    assert!(c.is_contract_paused(&target));
}

#[test]
fn scoped_pause_requires_approver_auth() {
    let env = Env::default();
    let (c, g) = setup(&env, 1);
    let target = Address::generate(&env);
    assert!(c
        .try_pause_contract(&vec![&env, g.get(0).unwrap()], &target, &reason(&env))
        .is_err());
    assert!(!c.is_contract_paused(&target));
}

#[test]
fn scoped_pause_aliases_and_guardian_rotation() {
    let env = Env::default();
    env.mock_all_auths();
    let (c, g) = setup(&env, 1);
    let target = Address::generate(&env);
    let old = g.get(0).unwrap();
    let new_g = Address::generate(&env);
    c.set_guardians(&vec![&env, old.clone()], &vec![&env, new_g.clone()], &1);
    assert_eq!(
        c.try_pause_scoped(&vec![&env, old], &target, &reason(&env)),
        Err(Ok(PauseRegistryError::NotGuardian.into()))
    );
    c.pause_scoped(&vec![&env, new_g.clone()], &target, &reason(&env));
    assert!(c.is_scoped_paused(&target));
    c.resume_scoped(&vec![&env, new_g], &target);
    assert!(!c.is_scoped_paused(&target));
}

// ── Pause expiry (#1310) ─────────────────────────────────────────────────────

fn set_time(env: &Env, ts: u64) {
    env.ledger().with_mut(|l| l.timestamp = ts);
}

fn last_event_topics(env: &Env) -> Vec<Val> {
    let events = env.events().all();
    let (_, topics, _) = events.last().unwrap();
    topics
}

fn topic(env: &Env, name: &str) -> Vec<Val> {
    vec![env, Symbol::new(env, name).into_val(env)]
}

#[test]
fn pause_without_max_duration_never_expires() {
    let env = Env::default();
    env.mock_all_auths();
    let (c, g) = setup(&env, 1);
    set_time(&env, 1_000);
    c.pause_all(&vec![&env, g.get(0).unwrap()], &reason(&env));
    assert_eq!(c.get_max_pause_duration(), 0);
    assert_eq!(c.get_pause_expiry(), None);
    set_time(&env, 1_000 + 10 * 365 * 86_400);
    assert!(c.is_paused());
    assert_eq!(
        c.try_expire_pause(),
        Err(Ok(PauseRegistryError::PauseNotExpired.into()))
    );
}

#[test]
fn pause_expires_after_max_duration() {
    let env = Env::default();
    env.mock_all_auths();
    let (c, g) = setup(&env, 1);
    let a = vec![&env, g.get(0).unwrap()];
    c.set_max_pause_duration(&a, &3_600);
    assert_eq!(last_event_topics(&env), topic(&env, "max_pause_set"));

    set_time(&env, 1_000);
    c.pause_all(&a, &reason(&env));
    assert_eq!(c.get_pause_expiry(), Some(4_600));

    set_time(&env, 4_599);
    assert!(c.is_paused());
    assert_eq!(
        c.try_expire_pause(),
        Err(Ok(PauseRegistryError::PauseNotExpired.into()))
    );

    set_time(&env, 4_600);
    assert!(!c.is_paused());
    c.expire_pause();
    assert_eq!(last_event_topics(&env), topic(&env, "pause_expired"));
    assert!(!c.is_paused());
    assert_eq!(c.get_pause_expiry(), None);
    assert_eq!(
        c.try_expire_pause(),
        Err(Ok(PauseRegistryError::NotPaused.into()))
    );
}

#[test]
fn confirm_pause_restarts_expiry_clock() {
    let env = Env::default();
    env.mock_all_auths();
    let (c, g) = setup(&env, 1);
    let a = vec![&env, g.get(0).unwrap()];
    c.set_max_pause_duration(&a, &3_600);
    set_time(&env, 1_000);
    c.pause_all(&a, &reason(&env));

    set_time(&env, 4_000);
    c.confirm_pause(&a);
    assert_eq!(last_event_topics(&env), topic(&env, "pause_confirmed"));
    assert_eq!(c.get_pause_expiry(), Some(7_600));

    set_time(&env, 5_000);
    assert!(c.is_paused());
    set_time(&env, 7_600);
    assert!(!c.is_paused());

    // Once lapsed it can no longer be re-confirmed, only paused afresh.
    assert_eq!(
        c.try_confirm_pause(&a),
        Err(Ok(PauseRegistryError::NotPaused.into()))
    );
}

#[test]
fn expired_pause_can_be_paused_again_and_not_resumed() {
    let env = Env::default();
    env.mock_all_auths();
    let (c, g) = setup(&env, 1);
    let a = vec![&env, g.get(0).unwrap()];
    c.set_max_pause_duration(&a, &100);
    set_time(&env, 1_000);
    c.pause_all(&a, &reason(&env));
    set_time(&env, 1_100);
    assert_eq!(c.try_resume_all(&a), Err(Ok(PauseRegistryError::NotPaused.into())));

    // A fresh pause settles the lapsed one (expiry recorded) and starts anew.
    c.pause_all(&a, &reason(&env));
    assert!(c.is_paused());
    assert_eq!(c.get_pause_expiry(), Some(1_200));
    let h = c.get_pause_history(&0, &10);
    assert_eq!(h.len(), 3);
    assert_eq!(h.get(1).unwrap().action, PauseAction::Expire);
    assert_eq!(h.get(2).unwrap().action, PauseAction::Pause);
}

#[test]
fn max_duration_requires_resume_quorum_and_can_be_disabled() {
    let env = Env::default();
    env.mock_all_auths();
    let (c, g) = setup(&env, 2);
    let one = vec![&env, g.get(0).unwrap()];
    let two = vec![&env, g.get(0).unwrap(), g.get(1).unwrap()];
    assert_eq!(
        c.try_set_max_pause_duration(&one, &100),
        Err(Ok(PauseRegistryError::ThresholdNotMet.into()))
    );
    c.set_max_pause_duration(&two, &100);
    set_time(&env, 1_000);
    c.pause_all(&two, &reason(&env));
    c.set_max_pause_duration(&two, &0);
    set_time(&env, 1_000_000);
    assert!(c.is_paused());
}

// ── Separate pause / resume thresholds (#1311) ──────────────────────────────

#[test]
fn initialize_sets_equal_thresholds() {
    let env = Env::default();
    let (c, _) = setup(&env, 2);
    let cfg = c.get_guardian_config();
    assert_eq!(cfg.pause_threshold, 2);
    assert_eq!(cfg.resume_threshold, 2);
}

#[test]
fn fewer_guardians_can_pause_than_resume() {
    let env = Env::default();
    env.mock_all_auths();
    let (c, g) = setup(&env, 2);
    let one = vec![&env, g.get(0).unwrap()];
    let two = vec![&env, g.get(0).unwrap(), g.get(1).unwrap()];
    let three = vec![&env, g.get(0).unwrap(), g.get(1).unwrap(), g.get(2).unwrap()];

    c.set_thresholds(&two, &1, &3);
    assert_eq!(last_event_topics(&env), topic(&env, "thresholds_set"));
    let cfg = c.get_guardian_config();
    assert_eq!((cfg.pause_threshold, cfg.resume_threshold), (1, 3));

    // One guardian is enough to pause, globally or for a single contract.
    c.pause_all(&one, &reason(&env));
    assert!(c.is_paused());
    let target = Address::generate(&env);
    c.pause_contract(&one, &target, &reason(&env));
    c.confirm_pause(&one);

    // Resuming needs all three.
    assert_eq!(c.try_resume_all(&two), Err(Ok(PauseRegistryError::ThresholdNotMet.into())));
    assert_eq!(
        c.try_resume_contract(&two, &target),
        Err(Ok(PauseRegistryError::ThresholdNotMet.into()))
    );
    c.resume_all(&three);
    c.resume_contract(&three, &target);
    assert!(!c.is_paused());
    assert!(!c.is_contract_paused(&target));

    // Configuration changes need the resume threshold too.
    assert_eq!(
        c.try_set_thresholds(&two, &1, &2),
        Err(Ok(PauseRegistryError::ThresholdNotMet.into()))
    );
    assert_eq!(
        c.try_set_guardians(&two, &g, &2),
        Err(Ok(PauseRegistryError::ThresholdNotMet.into()))
    );
}

#[test]
fn invalid_thresholds_rejected() {
    let env = Env::default();
    env.mock_all_auths();
    let (c, g) = setup(&env, 1);
    let a = vec![&env, g.get(0).unwrap()];
    // pause > resume
    assert_eq!(c.try_set_thresholds(&a, &3, &2), Err(Ok(PauseRegistryError::InvalidThreshold.into())));
    // resume > guardians
    assert_eq!(c.try_set_thresholds(&a, &1, &4), Err(Ok(PauseRegistryError::InvalidThreshold.into())));
    // zero pause threshold
    assert_eq!(c.try_set_thresholds(&a, &0, &2), Err(Ok(PauseRegistryError::InvalidThreshold.into())));
    // pause == resume == guardians is allowed
    c.set_thresholds(&a, &3, &3);
    let cfg = c.get_guardian_config();
    assert_eq!((cfg.pause_threshold, cfg.resume_threshold), (3, 3));
}

#[test]
fn set_guardians_resets_both_thresholds() {
    let env = Env::default();
    env.mock_all_auths();
    let (c, g) = setup(&env, 1);
    let a = vec![&env, g.get(0).unwrap()];
    c.set_thresholds(&a, &1, &2);
    let two = vec![&env, g.get(0).unwrap(), g.get(1).unwrap()];
    c.set_guardians(&two, &g, &3);
    let cfg = c.get_guardian_config();
    assert_eq!((cfg.pause_threshold, cfg.resume_threshold), (3, 3));
}

// ── Pause history (#1312) ────────────────────────────────────────────────────

#[test]
fn history_records_pause_and_resume() {
    let env = Env::default();
    env.mock_all_auths();
    let (c, g) = setup(&env, 2);
    let approvers = vec![&env, g.get(0).unwrap(), g.get(1).unwrap()];
    assert_eq!(c.get_pause_history_count(), 0);
    assert_eq!(c.get_pause_history(&0, &10).len(), 0);

    env.ledger().with_mut(|l| {
        l.sequence_number = 42;
        l.timestamp = 1_000;
    });
    c.pause_all(&approvers, &reason(&env));
    env.ledger().with_mut(|l| {
        l.sequence_number = 50;
        l.timestamp = 2_000;
    });
    c.resume_all(&approvers);
    let target = Address::generate(&env);
    let scoped_reason = String::from_str(&env, "oracle bug");
    c.pause_contract(&approvers, &target, &scoped_reason);
    c.resume_contract(&approvers, &target);

    assert_eq!(c.get_pause_history_count(), 4);
    let h = c.get_pause_history(&0, &10);
    assert_eq!(h.len(), 4);

    let p = h.get(0).unwrap();
    assert_eq!(p.action, PauseAction::Pause);
    assert_eq!(p.contract, None);
    assert_eq!(p.reason, Some(reason(&env)));
    assert_eq!(p.approvers, approvers);
    assert_eq!(p.ledger, 42);
    assert_eq!(p.timestamp, 1_000);

    let r = h.get(1).unwrap();
    assert_eq!(r.action, PauseAction::Resume);
    assert_eq!(r.contract, None);
    assert_eq!(r.reason, None);
    assert_eq!(r.approvers, approvers);
    assert_eq!(r.ledger, 50);

    let sp = h.get(2).unwrap();
    assert_eq!(sp.action, PauseAction::Pause);
    assert_eq!(sp.contract, Some(target.clone()));
    assert_eq!(sp.reason, Some(scoped_reason));

    let sr = h.get(3).unwrap();
    assert_eq!(sr.action, PauseAction::Resume);
    assert_eq!(sr.contract, Some(target));
}

#[test]
fn history_is_paginated() {
    let env = Env::default();
    env.mock_all_auths();
    let (c, g) = setup(&env, 1);
    let a = vec![&env, g.get(0).unwrap()];
    for _ in 0..3 {
        c.pause_all(&a, &reason(&env));
        c.resume_all(&a);
    }
    assert_eq!(c.get_pause_history_count(), 6);

    let page1 = c.get_pause_history(&0, &4);
    assert_eq!(page1.len(), 4);
    let page2 = c.get_pause_history(&4, &4);
    assert_eq!(page2.len(), 2);
    assert_eq!(page2.get(0).unwrap().action, PauseAction::Pause);
    assert_eq!(page2.get(1).unwrap().action, PauseAction::Resume);
    assert_eq!(c.get_pause_history(&6, &4).len(), 0);
    assert_eq!(c.get_pause_history(&100, &4).len(), 0);
    assert_eq!(c.get_pause_history(&0, &0).len(), 0);
    assert_eq!(c.get_pause_history(&u32::MAX, &u32::MAX).len(), 0);
}

#[test]
fn history_page_is_capped() {
    let env = Env::default();
    env.mock_all_auths();
    let (c, g) = setup(&env, 1);
    let a = vec![&env, g.get(0).unwrap()];
    let target = Address::generate(&env);
    for _ in 0..((MAX_HISTORY_PAGE / 2) + 1) {
        c.pause_contract(&a, &target, &reason(&env));
        c.resume_contract(&a, &target);
    }
    assert!(c.get_pause_history_count() > MAX_HISTORY_PAGE);
    assert_eq!(c.get_pause_history(&0, &1_000).len(), MAX_HISTORY_PAGE);
}

#[test]
fn history_records_confirm_and_expiry() {
    let env = Env::default();
    env.mock_all_auths();
    let (c, g) = setup(&env, 1);
    let a = vec![&env, g.get(0).unwrap()];
    c.set_max_pause_duration(&a, &100);
    set_time(&env, 1_000);
    c.pause_all(&a, &reason(&env));
    set_time(&env, 1_050);
    c.confirm_pause(&a);
    set_time(&env, 1_150);
    c.expire_pause();

    let h = c.get_pause_history(&0, &10);
    assert_eq!(h.len(), 3);
    assert_eq!(h.get(1).unwrap().action, PauseAction::Confirm);
    assert_eq!(h.get(1).unwrap().approvers, a);
    let e = h.get(2).unwrap();
    assert_eq!(e.action, PauseAction::Expire);
    assert_eq!(e.approvers.len(), 0);
    assert_eq!(e.timestamp, 1_150);
}
