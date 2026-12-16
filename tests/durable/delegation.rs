use super::{Database, remove_delegation_schema};
use reddington::delegation::{
    DelegationAuthority, DelegationOutcome, DelegationParent, DelegationRequest, DelegationScope,
    DelegationTool,
};
use reddington::model::Error;
use reddington::model_turns::{
    ModelFinish, ModelOutput, ModelTurnAdmission, ModelTurnLogin, ModelTurnPolicy, ModelTurnRequest,
};
use reddington::skills::SkillAccess;
use reddington::sqlite::SqliteStore;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::sync::Barrier;

const SESSION: &str = "session";
const PARENT: &str = "root";

fn login<'a>(profile: &'a str, nonce: &'a [u8; 32]) -> ModelTurnLogin<'a> {
    ModelTurnLogin {
        access: SkillAccess::Profile(profile),
        profile,
        scope_nonce: nonce,
    }
}

fn authority(scopes: &[DelegationScope]) -> DelegationAuthority<'_> {
    DelegationAuthority {
        authorized_logins: scopes,
    }
}

fn parent(scope: &DelegationScope) -> DelegationParent<'_> {
    DelegationParent {
        scope,
        session: SESSION,
        request_key: PARENT,
    }
}

fn seed(store: &mut SqliteStore, profile: &str, nonce: &[u8; 32], key: &str, complete: bool) {
    let turn = store
        .admit_model_turn(
            login(profile, nonce),
            SESSION,
            ModelTurnRequest {
                request_key: key.into(),
                input: "synthetic parent".into(),
                recall_key: None,
                skill: None,
                context_route: None,
            },
            ModelTurnPolicy {
                config_id: "fixture",
                granted: true,
                slot_reserved: true,
            },
            || Ok(0),
        )
        .unwrap();
    let ModelTurnAdmission::Admitted(dispatch) = turn else {
        panic!("new parent required")
    };
    if complete {
        store
            .complete_model_turn(
                login(profile, nonce),
                dispatch.receipt.id,
                ModelOutput {
                    text: "synthetic parent result".into(),
                    finish: ModelFinish::Stop,
                    usage: None,
                },
                || Ok(1),
            )
            .unwrap();
    }
}

fn request(key: &str, argument: Value) -> DelegationRequest {
    DelegationRequest {
        request_key: key.into(),
        tool: DelegationTool::Sum,
        manifest_sha256: DelegationTool::Sum.manifest().unwrap(),
        argument,
        approved: true,
    }
}

fn text_request(key: &str, text: &str) -> DelegationRequest {
    DelegationRequest {
        tool: DelegationTool::Uppercase,
        manifest_sha256: DelegationTool::Uppercase.manifest().unwrap(),
        ..request(key, json!(text))
    }
}

#[test]
fn v14_migration_preserves_the_parent_and_existing_notes() {
    let path = Database::new();
    let file = path.0.join("ledger.sqlite");
    let mut store = path.open();
    seed(&mut store, "alpha", &[1; 32], PARENT, true);
    store
        .remember("alpha", "note", "synthetic memory".into(), 2)
        .unwrap();
    let previous = store
        .model_turn(SkillAccess::Profile("alpha"), "alpha", SESSION, PARENT)
        .unwrap();
    drop(store);
    let legacy = Connection::open(&file).unwrap();
    remove_delegation_schema(&legacy);
    legacy.execute_batch("PRAGMA user_version=14").unwrap();
    drop(legacy);
    assert_eq!(
        reddington::backup::verify(&file).unwrap().schema_version,
        14
    );

    let mut upgraded = path.open();
    assert_eq!(
        reddington::backup::verify(&file).unwrap().schema_version,
        super::CURRENT_SCHEMA_VERSION
    );
    assert_eq!(
        upgraded
            .model_turn(SkillAccess::Profile("alpha"), "alpha", SESSION, PARENT)
            .unwrap(),
        previous
    );
    assert_eq!(
        upgraded.recall_at("alpha", "note", 2).unwrap().value,
        "synthetic memory"
    );
    let scope = DelegationScope::from_login(&login("alpha", &[1; 32])).unwrap();
    assert!(
        upgraded
            .admit_delegation(
                parent(&scope),
                request("one", json!([1])),
                &authority(std::slice::from_ref(&scope)),
                || Ok(2)
            )
            .is_ok()
    );
}

#[test]
fn binds_approval_and_receipt_access_to_the_original_completed_turn() {
    let path = Database::new();
    let mut store = path.open();
    seed(&mut store, "alpha", &[1; 32], PARENT, true);
    seed(&mut store, "alpha", &[1; 32], "in-progress", false);
    let alpha = DelegationScope::from_login(&login("alpha", &[1; 32])).unwrap();
    let replacement = DelegationScope::from_login(&login("alpha", &[2; 32])).unwrap();
    let beta = DelegationScope::from_login(&login("beta", &[3; 32])).unwrap();
    let active = [alpha.clone(), replacement.clone(), beta.clone()];
    let live = authority(&active);
    assert!(matches!(
        DelegationScope::from_login(&ModelTurnLogin {
            access: SkillAccess::Operator("admin"),
            ..login("alpha", &[1; 32])
        }),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        store.admit_delegation(
            parent(&alpha),
            request("one", json!([1])),
            &authority(&[]),
            || Ok(2)
        ),
        Err(Error::Forbidden)
    ));
    for unknown in [&replacement, &beta] {
        assert_eq!(
            store.admit_delegation(parent(unknown), request("one", json!([1])), &live, || Ok(2)),
            Err(Error::NotFound)
        );
    }
    assert_eq!(
        store.admit_delegation(
            DelegationParent {
                request_key: "in-progress",
                ..parent(&alpha)
            },
            request("one", json!([1])),
            &live,
            || Ok(2)
        ),
        Err(Error::NotFound)
    );
    let first = store
        .admit_delegation(parent(&alpha), request("one", json!([1])), &live, || Ok(2))
        .unwrap();
    let replay = store
        .admit_delegation(parent(&alpha), request("one", json!([1])), &live, || Ok(3))
        .unwrap();
    assert!(replay.reused);
    assert_eq!(first.receipt, replay.receipt);
    assert!(matches!(
        store.admit_delegation(parent(&alpha), request("one", json!([2])), &live, || Ok(3)),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        store.admit_delegation(
            parent(&alpha),
            DelegationRequest {
                approved: false,
                ..request("one", json!([1]))
            },
            &live,
            || Ok(3)
        ),
        Err(Error::Invalid(_))
    ));
    let id = first.receipt.id;
    assert!(matches!(
        store.delegation(parent(&replacement), &live, id, 3),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        store.cancel_delegation(parent(&replacement), &live, id, || Ok(3)),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        store.delegation_events(parent(&replacement), &live, id),
        Err(Error::NotFound)
    ));
    assert_eq!(
        store
            .delegation_events(parent(&alpha), &live, id)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn competes_on_independent_connections_and_fences_late_completion() {
    let path = Database::new();
    let mut store = path.open();
    seed(&mut store, "alpha", &[1; 32], PARENT, true);
    let alpha = DelegationScope::from_login(&login("alpha", &[1; 32])).unwrap();
    let active = [alpha.clone()];
    let live = authority(&active);
    let job = store
        .admit_delegation(parent(&alpha), request("one", json!([1, 2])), &live, || {
            Ok(10)
        })
        .unwrap();
    let ready = Barrier::new(2);
    let race = || {
        let mut contender = path.open();
        ready.wait();
        contender.claim_delegation(&live, || Ok(11)).unwrap()
    };
    let (left, right) = std::thread::scope(|scope| {
        let left = scope.spawn(race);
        let right = race();
        (left.join().unwrap(), right)
    });
    assert_ne!(left.is_some(), right.is_some());
    let first = left.or(right).unwrap();
    assert_eq!(first.argument(), &json!([1, 2]));
    assert!(
        store
            .claim_delegation(&live, || Ok(5_010))
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store.settle_delegation(
            &live,
            &first,
            DelegationOutcome::Succeeded(json!(3)),
            || Ok(5_011)
        ),
        Err(Error::StaleLease)
    );
    assert!(
        store
            .claim_delegation(&live, || Ok(5_260))
            .unwrap()
            .is_none()
    );
    let recovered = path
        .open()
        .claim_delegation(&live, || Ok(5_261))
        .unwrap()
        .unwrap();
    assert_eq!(recovered.id(), job.receipt.id);
    assert_eq!(
        store.settle_delegation(
            &live,
            &first,
            DelegationOutcome::Succeeded(json!(3)),
            || Ok(5_262)
        ),
        Err(Error::StaleLease)
    );
    store
        .settle_delegation(
            &live,
            &recovered,
            DelegationOutcome::Succeeded(json!(3)),
            || Ok(5_263),
        )
        .unwrap();
    let final_row = store
        .delegation(parent(&alpha), &live, recovered.id(), 5_263)
        .unwrap();
    assert_eq!((final_row.attempt, final_row.result), (2, Some(json!(3))));
    assert_eq!(
        store
            .cancel_delegation(parent(&alpha), &live, recovered.id(), || Ok(5_264))
            .unwrap()
            .state,
        "succeeded"
    );
    assert!(
        store
            .delegation(parent(&alpha), &live, recovered.id(), 305_263)
            .unwrap()
            .result
            .is_none()
    );
    store.recover_delegations(&live, 305_263).unwrap();
    assert_eq!(
        store
            .delegation_events(parent(&alpha), &live, recovered.id())
            .unwrap()
            .into_iter()
            .map(|e| e.kind)
            .collect::<Vec<_>>(),
        ["queued", "running", "retry_wait", "running", "succeeded"]
    );
}

#[test]
fn enforces_capacity_invalid_argument_and_bounded_retries() {
    let path = Database::new();
    let mut store = path.open();
    let active: Vec<_> = ["alpha", "beta", "gamma", "delta", "epsilon"]
        .iter()
        .enumerate()
        .map(|(i, profile)| {
            let nonce = [i as u8 + 1; 32];
            seed(&mut store, profile, &nonce, PARENT, true);
            DelegationScope::from_login(&login(profile, &nonce)).unwrap()
        })
        .collect();
    let alpha = &active[0];
    let live = authority(&active);
    assert!(matches!(
        store.admit_delegation(parent(alpha), request("one", json!([true])), &live, || Ok(
            9
        )),
        Err(Error::Invalid(_))
    ));
    for profile in &active[..4] {
        store
            .admit_delegation(parent(profile), request("one", json!([1])), &live, || {
                Ok(10)
            })
            .unwrap();
    }
    assert_eq!(
        store.admit_delegation(parent(alpha), request("second", json!([1])), &live, || Ok(
            11
        )),
        Err(Error::Capacity)
    );
    assert_eq!(
        store.admit_delegation(
            parent(&active[4]),
            request("one", json!([1])),
            &live,
            || Ok(11)
        ),
        Err(Error::Capacity)
    );

    let first = store.claim_delegation(&live, || Ok(11)).unwrap().unwrap();
    store
        .settle_delegation(&live, &first, DelegationOutcome::Transient, || Ok(12))
        .unwrap();
    // Other profiles can make progress during the first job's backoff.
    let another = store.claim_delegation(&live, || Ok(13)).unwrap().unwrap();
    assert_ne!(first.id(), another.id());
    store
        .settle_delegation(
            &live,
            &another,
            DelegationOutcome::Succeeded(json!(1)),
            || Ok(14),
        )
        .unwrap();
    let retry = store.claim_delegation(&live, || Ok(262)).unwrap().unwrap();
    assert_eq!(retry.id(), first.id());
    store
        .settle_delegation(&live, &retry, DelegationOutcome::Transient, || Ok(263))
        .unwrap();
    let dead = store
        .delegation(parent(alpha), &live, first.id(), 263)
        .unwrap();
    assert_eq!(dead.reason.as_deref(), Some("attempts_exhausted"));
    assert_eq!(dead.deadline_ms, 30_010);
    let second = store
        .admit_delegation(parent(alpha), request("second", json!([1])), &live, || {
            Ok(264)
        })
        .unwrap();
    store
        .cancel_delegation(parent(alpha), &live, second.receipt.id, || Ok(265))
        .unwrap();
    assert_eq!(
        store.admit_delegation(parent(alpha), request("third", json!([1])), &live, || Ok(
            266
        )),
        Err(Error::Capacity)
    );
}

#[test]
fn rechecks_revocation_restart_deadline_and_approved_argument() {
    let path = Database::new();
    let file = path.0.join("ledger.sqlite");
    let mut store = path.open();
    let alpha = DelegationScope::from_login(&login("alpha", &[1; 32])).unwrap();
    let active = [alpha.clone()];
    let live = authority(&active);
    for (index, stop) in ["revoked", "restart", "deadline", "tampered", "catalog"]
        .into_iter()
        .enumerate()
    {
        seed(&mut store, "alpha", &[1; 32], stop, true);
        let origin = || DelegationParent {
            request_key: stop,
            ..parent(&alpha)
        };
        let now = i64::try_from(index).unwrap() * 50_000 + 10;
        let job = store
            .admit_delegation(origin(), request("one", json!([1])), &live, || Ok(now))
            .unwrap();
        if stop == "tampered" || stop == "catalog" {
            let edit = Connection::open(&file).unwrap();
            if stop == "tampered" {
                edit.execute(
                    "UPDATE agent_delegation_payloads SET argument='[2]' WHERE job=?1",
                    [job.receipt.id],
                )
                .unwrap();
            } else {
                edit.execute(
                    "UPDATE agent_delegations SET manifest=?1 WHERE id=?2",
                    rusqlite::params!["f".repeat(64), job.receipt.id],
                )
                .unwrap();
            }
            assert!(
                store
                    .claim_delegation(&live, || Ok(now + 1))
                    .unwrap()
                    .is_none()
            );
            let receipt = store
                .delegation(origin(), &live, job.receipt.id, now + 2)
                .unwrap();
            assert_eq!(
                receipt.reason.as_deref(),
                Some(if stop == "tampered" {
                    "argument_changed"
                } else {
                    "catalog_changed"
                })
            );
            continue;
        }
        let claim = store
            .claim_delegation(&live, || {
                Ok(if stop == "deadline" {
                    now + 29_999
                } else {
                    now + 1
                })
            })
            .unwrap()
            .unwrap();
        match stop {
            "revoked" => {
                assert_eq!(
                    store.settle_delegation(
                        &authority(&[]),
                        &claim,
                        DelegationOutcome::Succeeded(json!(1)),
                        || Ok(now + 2)
                    ),
                    Err(Error::StaleLease)
                );
                assert!(matches!(
                    store.delegation(origin(), &authority(&[]), claim.id(), now + 3),
                    Err(Error::Forbidden)
                ));
            }
            "restart" => {
                path.open().interrupt_delegations(now + 2).unwrap();
                assert_eq!(
                    store.settle_delegation(
                        &live,
                        &claim,
                        DelegationOutcome::Succeeded(json!(1)),
                        || Ok(now + 3)
                    ),
                    Err(Error::StaleLease)
                );
            }
            _ => {
                assert_eq!(
                    store.settle_delegation(
                        &live,
                        &claim,
                        DelegationOutcome::Succeeded(json!(1)),
                        || Ok(now + 30_000)
                    ),
                    Err(Error::StaleLease)
                );
            }
        }
        let final_row = store
            .delegation(origin(), &live, claim.id(), now + 30_001)
            .unwrap();
        assert!(final_row.result.is_none());
        assert_eq!(
            final_row.reason.as_deref(),
            Some(match stop {
                "revoked" => "authorization_ended",
                "restart" => "server_restarted",
                _ => "deadline",
            })
        );
    }
}

#[test]
fn invalid_output_is_terminal_and_old_receipts_are_pruned() {
    let path = Database::new();
    let mut store = path.open();
    seed(&mut store, "alpha", &[1; 32], PARENT, true);
    let alpha = DelegationScope::from_login(&login("alpha", &[1; 32])).unwrap();
    let active = [alpha.clone()];
    let live = authority(&active);
    store
        .admit_delegation(parent(&alpha), text_request("one", "small"), &live, || {
            Ok(10)
        })
        .unwrap();
    let job = store.claim_delegation(&live, || Ok(11)).unwrap().unwrap();
    store
        .settle_delegation(
            &live,
            &job,
            DelegationOutcome::Succeeded(json!("a".repeat(8_193))),
            || Ok(12),
        )
        .unwrap();
    assert_eq!(
        store
            .delegation(parent(&alpha), &live, job.id(), 12)
            .unwrap()
            .reason
            .as_deref(),
        Some("invalid_output")
    );
    assert!(store.claim_delegation(&live, || Ok(13)).unwrap().is_none());
    store.recover_delegations(&live, 86_400_009).unwrap();
    assert!(
        store
            .delegation(parent(&alpha), &live, job.id(), 86_400_009)
            .is_ok()
    );
    store.recover_delegations(&live, 86_400_010).unwrap();
    assert_eq!(
        store.delegation(parent(&alpha), &live, job.id(), 86_400_010),
        Err(Error::NotFound)
    );
    let db = Connection::open(path.0.join("ledger.sqlite")).unwrap();
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM agent_delegation_events", [], |row| {
            row.get::<_, u32>(0)
        })
        .unwrap(),
        0
    );
}

#[test]
fn managed_backup_keeps_receipts_and_events_but_strips_payload_and_active_claims() {
    let path = Database::new();
    let file = path.0.join("ledger.sqlite");
    let copy = path.0.join("snapshot.sqlite");
    let mut store = path.open();
    seed(&mut store, "alpha", &[1; 32], PARENT, true);
    let alpha = DelegationScope::from_login(&login("alpha", &[1; 32])).unwrap();
    let active = [alpha.clone()];
    let live = authority(&active);
    let text = "synthetic-private-delegated-value";
    store
        .admit_delegation(parent(&alpha), text_request("one", text), &live, || Ok(10))
        .unwrap();
    let done = store.claim_delegation(&live, || Ok(11)).unwrap().unwrap();
    let output = text.to_uppercase();
    store
        .settle_delegation(
            &live,
            &done,
            DelegationOutcome::Succeeded(json!(output)),
            || Ok(12),
        )
        .unwrap();
    store
        .admit_delegation(parent(&alpha), text_request("two", text), &live, || Ok(13))
        .unwrap();
    let pending = store.claim_delegation(&live, || Ok(14)).unwrap().unwrap();
    reddington::backup::create(&file, &copy).unwrap();
    let snapshot = SqliteStore::open(&copy).unwrap();
    for marker in [text.as_bytes(), output.as_bytes()] {
        let bytes = std::fs::read(&copy).unwrap();
        assert!(!bytes.windows(marker.len()).any(|window| window == marker));
    }
    let final_row = snapshot
        .delegation(parent(&alpha), &live, done.id(), 14)
        .unwrap();
    assert_eq!(
        (final_row.state.as_str(), final_row.result),
        ("succeeded", None)
    );
    let interrupted = snapshot
        .delegation(parent(&alpha), &live, pending.id(), 14)
        .unwrap();
    assert_eq!(
        (interrupted.state.as_str(), interrupted.reason.as_deref()),
        ("interrupted", Some("backup_interrupted"))
    );
    let events = serde_json::to_string(
        &snapshot
            .delegation_events(parent(&alpha), &live, pending.id())
            .unwrap(),
    )
    .unwrap();
    assert!(!events.contains(text));
    assert!(events.contains("backup_interrupted"));
    assert_eq!(
        store
            .delegation(parent(&alpha), &live, pending.id(), 14)
            .unwrap()
            .state,
        "running"
    );
}
