use super::*;
use reddington::mcp_approval::Scope;
use reddington::workflow_mcp::{Authority, McpFailure};
use std::sync::{Arc, Barrier};

const FIXTURE: &str = "350811c5637e3e11fe34efc431e75e77c53c7dbea47f0125ebea3c5934a00b2b";
const NODE: &str = "preview";
const ISSUER: [u8; 32] = [11; 32];

fn operator() -> Scope {
    Scope {
        operator: "owner".into(),
        login_scope: [21; 32],
    }
}

fn authority(scope: &Scope) -> Authority<'_> {
    Authority {
        scope,
        issuer: &ISSUER,
        fixture: FIXTURE,
    }
}

fn document() -> Workflow {
    serde_json::from_str(include_str!("../fixtures/workflow-mcp-v2.json")).unwrap()
}

fn request() -> StartRun {
    StartRun {
        workflow_id: document().id,
        ..admission(Some("same"))
    }
}

fn publish_fixture(db: &mut SqliteStore, workflow: Workflow, expected_revision: Option<i64>) {
    db.publish_mcp(
        Publication {
            workflow,
            expected_revision,
        },
        FIXTURE,
    )
    .unwrap();
}

fn admit(db: &mut SqliteStore) -> i64 {
    db.submit_mcp(request(), FIXTURE, 1).unwrap().run_id
}

fn waiting(db: &mut SqliteStore) -> i64 {
    publish_fixture(db, document(), None);
    let run = admit(db);
    assert!(tick(db, &PureExecutor, "ordinary", || 10).unwrap());
    run
}

fn approve(db: &mut SqliteStore, id: i64, scope: &Scope, now: i64) -> i64 {
    let proposal = db.mcp_proposal(id, NODE).unwrap();
    db.approve_workflow_mcp(id, NODE, &proposal, &authority(scope), now)
        .unwrap()
        .generation
}

#[test]
fn approval_uses_checkpoint_and_pinned_revision_and_requires_authenticated_server() {
    let path = Database::new();
    let mut db = path.open();
    let doc = document();
    assert!(
        db.publish(Publication {
            workflow: doc.clone(),
            expected_revision: None
        })
        .is_err()
    );
    assert!(
        db.publish_mcp(
            Publication {
                workflow: doc.clone(),
                expected_revision: None
            },
            &"0".repeat(64)
        )
        .is_err()
    );
    publish_fixture(&mut db, doc, None);
    let connection = rusqlite::Connection::open(path.0.join("ledger.sqlite")).unwrap();
    connection
        .execute_batch(
            "CREATE TRIGGER detect_unchecked_admission BEFORE INSERT ON runs
         BEGIN SELECT RAISE(ABORT, 'attempted storage write before pure admission'); END;",
        )
        .unwrap();
    assert!(matches!(db.submit(request(), 1), Err(Error::Forbidden)));
    assert!(db.runs(&document().id, i64::MAX).unwrap().is_empty());
    connection
        .execute_batch("DROP TRIGGER detect_unchecked_admission")
        .unwrap();
    let run = admit(&mut db);
    assert_eq!(db.mcp_proposal(run, NODE), Err(Error::NotFound));
    let mut edited = document();
    edited.nodes[1].mcp.as_mut().unwrap().arguments =
        serde_json::from_value(json!({"text":"new revision","limit":2})).unwrap();
    publish_fixture(&mut db, edited, Some(1));
    assert!(tick(&mut db, &PureExecutor, "ordinary", || 10).unwrap());
    let proposal = db.mcp_proposal(run, NODE).unwrap();
    assert_eq!(
        proposal.proposal_sha256,
        "a9c51636cc4fdaf7ec90cd251839b9802658fc1cfcfe4b5c97d7cdfeb9303ab7"
    );
    assert_eq!(db.run(run).unwrap().revision, 1);
    assert!(matches!(db.submit(request(), 11), Err(Error::Forbidden)));
    assert!(db.submit_mcp(request(), &"0".repeat(64), 11).is_err());
    assert!(db.submit_mcp(request(), FIXTURE, 11).unwrap().reused);
    assert_eq!(db.mcp_proposal(run, NODE).unwrap(), proposal);
    let mut wrong = proposal.clone();
    wrong.proposal_sha256 = "0".repeat(64);
    assert!(
        db.approve_workflow_mcp(run, NODE, &wrong, &authority(&operator()), 12)
            .is_err()
    );

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_reddington"))
        .env_clear()
        .env("REDDINGTON_DB", path.0.join("ledger.sqlite"))
        .env("REDDINGTON_ADDR", "127.0.0.1:0")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("workflow v2 storage requires operator authentication")
    );
    assert!(output.stdout.is_empty());
}

#[test]
fn concurrent_approval_and_reservation_each_have_one_winner() {
    let path = Database::new();
    let mut db = path.open();
    let run = waiting(&mut db);
    let proposal = db.mcp_proposal(run, NODE).unwrap();
    let mut second = path.open();
    let mut third = path.open();
    let race = Arc::new(Barrier::new(2));
    let results = std::thread::scope(|s| {
        let first = s.spawn(|| {
            race.wait();
            second.approve_workflow_mcp(run, NODE, &proposal, &authority(&operator()), 20)
        });
        let other = s.spawn(|| {
            race.wait();
            third.approve_workflow_mcp(run, NODE, &proposal, &authority(&operator()), 20)
        });
        [first.join().unwrap(), other.join().unwrap()]
    });
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(result, Err(Error::Conflict(_))))
            .count(),
        1
    );
    assert!(db.claim("ordinary", 21).unwrap().is_none());

    let results = std::thread::scope(|s| {
        let first = s.spawn(|| {
            race.wait();
            second.reserve_workflow_mcp(run, NODE, 1, &authority(&operator()), "first", || Ok(22))
        });
        let other = s.spawn(|| {
            race.wait();
            third.reserve_workflow_mcp(run, NODE, 1, &authority(&operator()), "second", || Ok(22))
        });
        [first.join().unwrap(), other.join().unwrap()]
    });
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    let events = db.events(run, 0, 100).unwrap();
    let approval = events
        .iter()
        .find(|event| event.kind == "step.mcp_approved")
        .unwrap();
    let reservations: Vec<_> = db
        .events(run, approval.sequence, 100)
        .unwrap()
        .into_iter()
        .filter(|event| event.kind == "step.mcp_reserved")
        .collect();
    assert_eq!(reservations.len(), 1);
    assert_eq!(reservations[0].approval_generation, Some(1));
    assert_eq!(reservations[0].operator.as_deref(), Some("owner"));
    let audit = serde_json::to_string(&events).unwrap();
    for private in ["áβ💡ok", "login_scope", "issuer"] {
        assert!(!audit.contains(private));
    }
}

#[test]
fn authority_and_receipt_expiry_cannot_be_reused() {
    let path = Database::new();
    let mut db = path.open();
    let run = waiting(&mut db);
    let scope = operator();
    let first = approve(&mut db, run, &scope, 20);
    let other_login = Scope {
        login_scope: [22; 32],
        ..scope.clone()
    };
    let other_actor = Scope {
        operator: "other".into(),
        ..scope.clone()
    };
    let issuer = [12; 32];
    for wrong in [
        authority(&other_login),
        authority(&other_actor),
        Authority {
            issuer: &issuer,
            ..authority(&scope)
        },
        Authority {
            fixture: &"0".repeat(64),
            ..authority(&scope)
        },
    ] {
        assert!(matches!(
            db.reserve_workflow_mcp(run, NODE, first, &wrong, "w", || Ok(22)),
            Err(Error::Forbidden)
        ));
    }
    assert!(matches!(
        db.reserve_workflow_mcp(run, NODE, first, &authority(&scope), "w", || Ok(19)),
        Err(Error::Forbidden)
    ));
    let last = 600_009;
    assert!(
        db.reserve_workflow_mcp(run, NODE, first, &authority(&scope), "w", || Ok(120_020))
            .is_err()
    );
    assert!(db.claim("ordinary", 120_020).unwrap().is_none());
    assert_eq!(
        db.run(run)
            .unwrap()
            .steps
            .iter()
            .find(|step| step.node_id == NODE)
            .unwrap()
            .state,
        "awaiting_approval"
    );
    let second = approve(&mut db, run, &other_login, last);
    assert_eq!(second, first + 1);
    assert!(
        db.reserve_workflow_mcp(run, NODE, first, &authority(&scope), "w", || Ok(last))
            .is_err()
    );
    assert!(
        db.reserve_workflow_mcp(run, NODE, second, &authority(&other_login), "w", || Ok(
            last + 1
        ))
        .is_err()
    );
    assert!(db.claim("ordinary", last + 1).unwrap().is_none());
    let view = db.run(run).unwrap();
    let step = view.steps.iter().find(|step| step.node_id == NODE).unwrap();
    assert_eq!(step.attempt, 0);
    assert_eq!(step.failure.as_deref(), Some("mcp_approval_wait_expired"));
    assert_eq!(view.state, "dead_letter");
}

#[test]
fn reservation_commit_and_recovery_are_atomic_and_never_retry() {
    let path = Database::new();
    let mut db = path.open();
    let run = waiting(&mut db);
    let scope = operator();
    let generation = approve(&mut db, run, &scope, 20);
    let inspector = rusqlite::Connection::open(path.0.join("ledger.sqlite")).unwrap();
    inspector.execute_batch(
        "CREATE TRIGGER fail_reservation BEFORE INSERT ON events WHEN NEW.kind='step.mcp_reserved'
         BEGIN SELECT RAISE(ABORT,'deterministic interrupted transaction'); END;",
    ).unwrap();
    assert!(
        db.reserve_workflow_mcp(run, NODE, generation, &authority(&scope), "w", || Ok(21))
            .is_err()
    );
    inspector
        .execute_batch("DROP TRIGGER fail_reservation;")
        .unwrap();
    let lease = db
        .reserve_workflow_mcp(run, NODE, generation, &authority(&scope), "w", || Ok(22))
        .unwrap();
    assert_eq!(lease.deadline_ms(), 10_022);
    assert!(lease.arguments().matches("áβ💡", true));
    drop(db);
    let mut db = path.open();
    assert!(db.claim("ordinary", lease.deadline_ms()).unwrap().is_none());
    let view = db.run(run).unwrap();
    let step = view.steps.iter().find(|step| step.node_id == NODE).unwrap();
    assert_eq!(step.attempt, 1);
    assert_eq!(step.failure.as_deref(), Some("mcp_outcome_unknown"));
    assert_eq!(
        db.finish_workflow_mcp(&lease, "áβ💡", true, || 10_023),
        Err(Error::StaleLease)
    );
    assert!(
        db.reserve_workflow_mcp(run, NODE, generation, &authority(&scope), "w", || Ok(
            10_024
        ))
        .is_err()
    );
    let consumed: i64 = inspector
        .query_row(
            "SELECT consumed_ms FROM workflow_mcp_approvals WHERE run_id=?1 AND generation=?2",
            [run, generation],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(consumed, 22);
}

#[test]
fn completion_is_fenced_and_releases_only_validated_output() {
    let path = Database::new();
    let mut db = path.open();
    let mut doc = document();
    doc.nodes.push(workflow(4).nodes[1].clone());
    doc.edges.push(reddington::model::Edge {
        from: NODE.into(),
        to: "set".into(),
        from_port: None,
        from_route: None,
        to_port: None,
    });
    publish_fixture(&mut db, doc, None);
    let run = admit(&mut db);
    assert!(tick(&mut db, &PureExecutor, "ordinary", || 10).unwrap());
    let scope = operator();
    let generation = approve(&mut db, run, &scope, 20);
    let lease = db
        .reserve_workflow_mcp(run, NODE, generation, &authority(&scope), "w", || Ok(22))
        .unwrap();
    let forged = reddington::model::Claim {
        run_id: run,
        node: document().nodes[1].clone(),
        input: Default::default(),
        worker: "w".into(),
        epoch: 1,
        attempt: 1,
        deadline_ms: lease.deadline_ms(),
    };
    let output = serde_json::from_value(json!({"preview":"áβ💡","truncated":true})).unwrap();
    assert_eq!(db.finish(&forged, &output, 23), Err(Error::StaleLease));
    assert_eq!(db.heartbeat(&forged, 23), Err(Error::StaleLease));
    assert_eq!(
        db.fail(&forged, Failure::Transient, 23),
        Err(Error::StaleLease)
    );
    assert!(
        db.finish_workflow_mcp(&lease, "forged", false, || 23)
            .is_err()
    );
    assert!(db.claim("ordinary", 23).unwrap().is_none());
    db.finish_workflow_mcp(&lease, "áβ💡", true, || 23).unwrap();
    assert_eq!(
        db.finish_workflow_mcp(&lease, "áβ💡", true, || 24),
        Err(Error::StaleLease)
    );
    assert!(tick(&mut db, &PureExecutor, "ordinary", || 25).unwrap());
    let view = db.run(run).unwrap();
    assert_eq!(view.state, "succeeded");
    assert_eq!(
        view.output["set"],
        *json!({"preview":"áβ💡","truncated":true,"value":4})
            .as_object()
            .unwrap()
    );
}

#[test]
fn restored_receipt_requires_new_authority_and_replay_requires_new_approval() {
    let path = Database::new();
    let mut db = path.open();
    let run = waiting(&mut db);
    let scope = operator();
    let generation = approve(&mut db, run, &scope, 20);
    let backup = path.0.join("restored.sqlite");
    assert_eq!(
        reddington::backup::create(&path.0.join("ledger.sqlite"), &backup)
            .unwrap()
            .schema_version,
        super::CURRENT_SCHEMA_VERSION
    );
    let mut restored = SqliteStore::open(backup).unwrap();
    let issuer = [12; 32];
    let new = Authority {
        issuer: &issuer,
        ..authority(&scope)
    };
    assert!(matches!(
        restored.reserve_workflow_mcp(run, NODE, generation, &new, "w", || Ok(22)),
        Err(Error::Forbidden)
    ));
    let proposal = restored.mcp_proposal(run, NODE).unwrap();
    let replacement = restored
        .approve_workflow_mcp(run, NODE, &proposal, &new, 23)
        .unwrap();
    assert!(
        restored
            .reserve_workflow_mcp(run, NODE, generation, &authority(&scope), "w", || Ok(24))
            .is_err()
    );
    restored.cancel(run, 25).unwrap();
    assert!(
        restored
            .reserve_workflow_mcp(run, NODE, replacement.generation, &new, "w", || Ok(26))
            .is_err()
    );
    assert!(matches!(restored.replay(run, 27), Err(Error::Forbidden)));
    let replay = restored.replay_mcp(run, FIXTURE, 27).unwrap();
    assert_ne!(replay.run_id, run);
    assert!(tick(&mut restored, &PureExecutor, "ordinary", || 28).unwrap());
    let replay_proposal = restored.mcp_proposal(replay.run_id, NODE).unwrap();
    assert_ne!(replay_proposal.proposal_sha256, proposal.proposal_sha256);
    assert_eq!(replay_proposal.generation, 0);
    let generation = approve(&mut restored, replay.run_id, &scope, 29);
    let lease = restored
        .reserve_workflow_mcp(
            replay.run_id,
            NODE,
            generation,
            &authority(&scope),
            "w",
            || Ok(30),
        )
        .unwrap();
    restored.cancel(replay.run_id, 31).unwrap();
    assert_eq!(
        restored.fail_workflow_mcp(&lease, McpFailure::Failed, || 32),
        Err(Error::StaleLease)
    );
    assert_eq!(
        restored.finish_workflow_mcp(&lease, "áβ💡", true, || 32),
        Err(Error::StaleLease)
    );
}
