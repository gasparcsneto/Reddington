use super::{Database, admission, publish};
use reddington::agent::{DeterministicProvider, TurnRequest};
use reddington::model::Error;
use reddington::model_turns::{
    MAX_MODEL_OUTPUT_BYTES, MODEL_TURN_WINDOW_MS, ModelFinish, ModelOutput, ModelTurnAdmission,
    ModelTurnDispatch, ModelTurnLogin, ModelTurnPolicy, ModelTurnRequest, ModelTurnStop,
    ModelUsage,
};
use reddington::ports::ExecutionQueue;
use reddington::skills::{GrantChange, SkillAccess, SkillSelection};
use reddington::sqlite::SqliteStore;
use std::sync::Barrier;

const ALPHA: SkillAccess<'static> = SkillAccess::Profile("alpha");
const BETA: SkillAccess<'static> = SkillAccess::Profile("beta");
const OPERATOR: SkillAccess<'static> = SkillAccess::Operator("operator");

fn login() -> ModelTurnLogin<'static> {
    ModelTurnLogin {
        access: ALPHA,
        profile: "alpha",
        scope_nonce: &[1; 32],
    }
}

fn policy() -> ModelTurnPolicy<'static> {
    ModelTurnPolicy {
        config_id: "local-v1",
        granted: true,
        slot_reserved: true,
    }
}

fn request(key: &str) -> ModelTurnRequest {
    ModelTurnRequest {
        request_key: key.into(),
        input: "Private prompt marker".into(),
        recall_key: None,
        skill: None,
        context_route: None,
    }
}

fn admit(store: &mut SqliteStore, request: ModelTurnRequest, now: i64) -> ModelTurnDispatch {
    let ModelTurnAdmission::Admitted(dispatch) = store
        .admit_model_turn(login(), "session", request, policy(), || Ok(now))
        .unwrap()
    else {
        panic!("expected a new attempt");
    };
    dispatch
}

fn result() -> ModelOutput {
    ModelOutput {
        text: "Confirmed output".into(),
        finish: ModelFinish::Stop,
        usage: Some(ModelUsage {
            prompt_tokens: Some(12),
            completion_tokens: None,
        }),
    }
}

#[test]
fn admission_checks_identity_liveness_model_grant_and_slot() {
    let path = Database::new();
    let mut store = path.open();
    for access in [SkillAccess::Legacy, OPERATOR, BETA] {
        assert!(matches!(
            store.admit_model_turn(
                ModelTurnLogin { access, ..login() },
                "session",
                request("first"),
                policy(),
                || Ok(0)
            ),
            Err(Error::Forbidden)
        ));
    }
    assert!(matches!(
        store.admit_model_turn(
            login(),
            "session",
            request("first"),
            ModelTurnPolicy {
                granted: false,
                ..policy()
            },
            || Ok(0)
        ),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        store.admit_model_turn(login(), "session", request("first"), policy(), || Err(
            Error::Forbidden
        )),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        store.admit_model_turn(
            login(),
            "session",
            request("first"),
            ModelTurnPolicy {
                slot_reserved: false,
                ..policy()
            },
            || Ok(0)
        ),
        Err(Error::Capacity)
    ));
    assert_eq!(
        store.model_turn(ALPHA, "alpha", "session", "first"),
        Err(Error::NotFound)
    );
    assert!(
        serde_json::from_str::<ModelTurnRequest>(
            r#"{"request_key":"first","input":"text","tool":{"id":"example"}}"#
        )
        .is_err()
    );
    assert!(matches!(
        store.admit_model_turn(
            login(),
            "session",
            ModelTurnRequest {
                input: "é".repeat(2049),
                ..request("first")
            },
            policy(),
            || Ok(0)
        ),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn independent_connections_issue_one_attempt_and_retrieve_it_with_the_slot_occupied() {
    let path = Database::new();
    let mut first = path.open();
    let mut second = path.open();
    let ready = Barrier::new(2);
    let submit = |store: &mut SqliteStore| {
        ready.wait();
        store
            .admit_model_turn(login(), "session", request("same"), policy(), || Ok(1))
            .unwrap()
    };
    let pair = std::thread::scope(|scope| {
        let left = scope.spawn(|| submit(&mut first));
        let right = scope.spawn(|| submit(&mut second));
        (left.join().unwrap(), right.join().unwrap())
    });
    let (fresh, existing) = match pair {
        (ModelTurnAdmission::Admitted(fresh), ModelTurnAdmission::Existing(existing))
        | (ModelTurnAdmission::Existing(existing), ModelTurnAdmission::Admitted(fresh)) => {
            (fresh, existing)
        }
        _ => panic!("expected one admission and one existing receipt"),
    };
    assert_eq!(fresh.receipt, existing);

    let ModelTurnAdmission::Existing(repeated) = second
        .admit_model_turn(
            login(),
            "session",
            request("same"),
            ModelTurnPolicy {
                slot_reserved: false,
                config_id: "local-v2",
                ..policy()
            },
            || Ok(2),
        )
        .unwrap()
    else {
        panic!("existing request should stay retrievable");
    };
    assert_eq!(repeated.config_id, "local-v1");
    assert!(matches!(
        second.admit_model_turn(
            login(),
            "session",
            ModelTurnRequest {
                input: "Different request".into(),
                ..request("same")
            },
            policy(),
            || Ok(2)
        ),
        Err(Error::Conflict(_))
    ));
}

#[test]
fn skill_generation_and_private_memory_are_resolved_in_the_admission_transaction() {
    let path = Database::new();
    let mut store = path.open();
    let reference = store
        .draft_skill(
            OPERATOR,
            include_bytes!("../fixtures/skill-package-v1.json"),
            0,
            1,
        )
        .unwrap();
    store.publish_skill(OPERATOR, &reference, 2).unwrap();
    let grant = |reference, generation| GrantChange {
        profile: "alpha",
        skill_id: "outline-notes",
        reference,
        expected_generation: generation,
    };
    store
        .change_skill_grant(OPERATOR, &["alpha"], grant(Some(&reference), 0), 3)
        .unwrap();
    store
        .remember("beta", "note", "Other profile".into(), 4)
        .unwrap();
    let selected = || ModelTurnRequest {
        recall_key: Some("note".into()),
        skill: Some(SkillSelection {
            reference: reference.clone(),
            generation: 1,
        }),
        ..request("attached")
    };
    assert!(matches!(
        store.admit_model_turn(login(), "session", selected(), policy(), || Ok(5)),
        Err(Error::NotFound)
    ));

    store
        .remember("alpha", "note", "Private memory marker".into(), 6)
        .unwrap();
    let dispatch = admit(&mut store, selected(), 7);
    let mut second = path.open();
    second
        .remember("alpha", "note", "Updated note".into(), 8)
        .unwrap();
    second
        .change_skill_grant(OPERATOR, &["alpha"], grant(None, 1), 9)
        .unwrap();
    second
        .change_skill_grant(OPERATOR, &["alpha"], grant(Some(&reference), 2), 10)
        .unwrap();
    assert!(matches!(
        second.admit_model_turn(login(), "session", selected(), policy(), || Ok(11)),
        Err(Error::Forbidden)
    ));
    assert_eq!(dispatch.memory.unwrap().value, "Private memory marker");
    assert_eq!(dispatch.skill.as_ref().unwrap().reference, reference);
    let r = second
        .model_turn(ALPHA, "alpha", "session", "attached")
        .unwrap();
    assert_eq!(r.context.memory.as_ref().unwrap().updated_ms, 6);
    assert_eq!(r.context.skill.as_ref().unwrap().generation, 1);
    let json = serde_json::to_string(&r).unwrap();
    assert!(!json.contains(&dispatch.input));
    assert!(!json.contains("Private memory marker"));
    assert!(!json.contains(&dispatch.skill.unwrap().markdown));
    assert!(!json.contains("request_digest") && !json.contains("login_digest"));
    let check = rusqlite::Connection::open(path.0.join("ledger.sqlite")).unwrap();
    let stored: String = check
        .query_row(
            "SELECT context || hex(request_digest) || hex(login_digest) FROM model_turns",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!stored.contains("Private prompt marker") && !stored.contains("Private memory marker"));
}

#[test]
fn completion_is_session_bound_and_terminal_transitions_are_fenced() {
    let path = Database::new();
    let mut store = path.open();
    let fresh = admit(&mut store, request("first"), 10).receipt;
    let mut second = path.open();
    assert_eq!(
        second.model_turn(BETA, "alpha", "session", "first"),
        Err(Error::Forbidden)
    );
    assert_eq!(
        second.complete_model_turn(
            ModelTurnLogin {
                scope_nonce: &[2; 32],
                ..login()
            },
            fresh.id,
            result(),
            || Ok(11)
        ),
        Err(Error::StaleLease)
    );
    assert_eq!(
        second.complete_model_turn(login(), fresh.id, result(), || Err(Error::Forbidden)),
        Err(Error::Forbidden)
    );
    assert!(matches!(
        second.complete_model_turn(
            login(),
            fresh.id,
            ModelOutput {
                text: "x".repeat(MAX_MODEL_OUTPUT_BYTES + 1),
                ..result()
            },
            || Ok(11)
        ),
        Err(Error::Invalid(_))
    ));
    assert_eq!(
        second.complete_model_turn(login(), fresh.id, result(), || Ok(fresh.deadline_ms)),
        Err(Error::StaleLease)
    );
    store
        .complete_model_turn(login(), fresh.id, result(), || Ok(12))
        .unwrap();
    assert_eq!(
        second.stop_model_turn(fresh.id, ModelTurnStop::Disconnected, 13),
        Err(Error::StaleLease)
    );
    assert_eq!(
        second.complete_model_turn(login(), fresh.id, result(), || Ok(14)),
        Err(Error::StaleLease)
    );
    assert_eq!(
        second
            .model_turn(ALPHA, "alpha", "session", "first")
            .unwrap()
            .result,
        Some(result())
    );

    let stopped = admit(&mut store, request("stopped"), 20).receipt;
    second
        .stop_model_turn(stopped.id, ModelTurnStop::SessionEnded, 21)
        .unwrap();
    assert_eq!(
        store.complete_model_turn(login(), stopped.id, result(), || Ok(22)),
        Err(Error::StaleLease)
    );
    let stored = store
        .model_turn(ALPHA, "alpha", "session", "stopped")
        .unwrap();
    assert_eq!(stored.state, "cancelled");
    assert_eq!(stored.reason.as_deref(), Some("session_ended"));
    assert!(stored.result.is_none());

    let failed = admit(&mut store, request("failed"), 30).receipt;
    second
        .stop_model_turn(failed.id, ModelTurnStop::Timeout, 30 + MODEL_TURN_WINDOW_MS)
        .unwrap();
    let stored = second
        .model_turn(ALPHA, "alpha", "session", "failed")
        .unwrap();
    assert_eq!(stored.state, "failed");
    assert_eq!(stored.reason.as_deref(), Some("timeout"));
    assert!(stored.result.is_none());
}

#[test]
fn cancellation_and_completion_contend_for_one_terminal_state() {
    let path = Database::new();
    let mut producer = path.open();
    let id = admit(&mut producer, request("race"), 10).receipt.id;
    let canceller = path.open();
    let ready = Barrier::new(2);
    let cancel_ready = &ready;
    let (completed, cancelled) = std::thread::scope(|scope| {
        let complete = scope.spawn(|| {
            ready.wait();
            producer.complete_model_turn(login(), id, result(), || Ok(11))
        });
        let cancel = scope.spawn(move || {
            cancel_ready.wait();
            canceller.stop_model_turn(id, ModelTurnStop::Disconnected, 11)
        });
        (complete.join().unwrap(), cancel.join().unwrap())
    });
    let final_turn = producer
        .model_turn(ALPHA, "alpha", "session", "race")
        .unwrap();
    match (completed, cancelled) {
        (Ok(()), Err(Error::StaleLease)) => {
            assert_eq!(final_turn.state, "succeeded");
            assert_eq!(final_turn.result, Some(result()));
        }
        (Err(Error::StaleLease), Ok(())) => {
            assert_eq!(final_turn.state, "cancelled");
            assert_eq!(final_turn.result, None);
        }
        other => panic!("one transition must win: {other:?}"),
    }
}

#[test]
fn v8_upgrade_and_backup_recovery_preserve_data_without_redispatch() {
    let path = Database::new();
    let source = path.0.join("ledger.sqlite");
    let mut store = path.open();
    publish(&mut store, 7, None);
    let run = store.submit(admission(None), 1).unwrap().run_id;
    store
        .remember("alpha", "note", "Before migration".into(), 2)
        .unwrap();
    let previous = store
        .agent_turn(
            "alpha",
            "session",
            TurnRequest {
                request_key: "same".into(),
                input: "Legacy deterministic turn".into(),
                recall_key: Some("note".into()),
                tool: None,
                skill: None,
            },
            &DeterministicProvider,
            3,
        )
        .unwrap();
    drop(store);

    let v8 = rusqlite::Connection::open(&source).unwrap();
    super::remove_memory_sharing_schema(&v8);
    v8.execute_batch(
        "DROP INDEX profile_memory_expiry; ALTER TABLE profile_memory DROP COLUMN expires_ms;
         DROP TABLE model_turns; PRAGMA user_version=8;",
    )
    .unwrap();
    drop(v8);
    assert_eq!(
        reddington::backup::verify(&source).unwrap().schema_version,
        8
    );
    let mut upgraded = path.open();
    assert_eq!(upgraded.run(run).unwrap().state, "queued");
    assert_eq!(
        upgraded.recall("alpha", "note").unwrap().value,
        "Before migration"
    );
    let history = upgraded
        .agent_history("alpha", "session", i64::MAX)
        .unwrap();
    assert_eq!(history[0].id, previous.id);
    assert_eq!(history[0].reply.text, previous.reply.text);

    let fresh = admit(&mut upgraded, request("same"), 10).receipt;
    let backup = path.0.join("backup.sqlite");
    assert_eq!(
        reddington::backup::create(&source, &backup)
            .unwrap()
            .schema_version,
        super::CURRENT_SCHEMA_VERSION
    );
    let mut restored = SqliteStore::open(&backup).unwrap();
    assert_eq!(
        restored.recover_model_turns(fresh.deadline_ms - 1).unwrap(),
        0
    );
    assert_eq!(restored.recover_model_turns(fresh.deadline_ms).unwrap(), 1);
    assert_eq!(
        restored.recover_model_turns(fresh.deadline_ms + 1).unwrap(),
        0
    );
    assert_eq!(
        restored.complete_model_turn(login(), fresh.id, result(), || Ok(11)),
        Err(Error::StaleLease)
    );
    let ModelTurnAdmission::Existing(known) = restored
        .admit_model_turn(login(), "session", request("same"), policy(), || {
            Ok(fresh.deadline_ms + 1)
        })
        .unwrap()
    else {
        panic!("an interrupted turn must not be dispatched again");
    };
    assert_eq!(known.id, fresh.id);
    assert_eq!(known.state, "interrupted");
    assert_eq!(known.reason.as_deref(), Some("deadline_elapsed"));
    assert!(known.result.is_none());
    assert_eq!(
        upgraded
            .model_turn(ALPHA, "alpha", "session", "same")
            .unwrap()
            .state,
        "running"
    );
}
