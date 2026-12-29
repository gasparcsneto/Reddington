//! Run ceilings (tokens, cost, steps) at the queue, and the release gate that
//! holds a published workflow to its test suite.
use super::Database;
use reddington::model::{Claim, Error, Publication, StartRun};
use reddington::ports::{ExecutionQueue, Failure, WorkflowStore};
use reddington::published_apps::PublishDraft;
use reddington::run_limits::{LimitKind, StepSpend};
use reddington::sqlite::SqliteStore;
use reddington::workflow_tests::{WorkflowTestCaseResult, WorkflowTestDraft, WorkflowTestUpdate};
use serde_json::{Value, json};

fn raw(path: &Database) -> rusqlite::Connection {
    rusqlite::Connection::open(path.0.join("ledger.sqlite")).unwrap()
}

fn provider(store: &mut SqliteStore) {
    store
        .create_model_provider(
            reddington::model_providers::ProviderDraft {
                id: "cloud".into(),
                name: "Cloud model".into(),
                kind: reddington::model_providers::ProviderKind::OpenaiCompatible,
                classification: reddington::model_providers::Classification::Standard,
                locality: reddington::model_providers::Locality::Local,
                model_id: "m".into(),
                base_url: Some("http://127.0.0.1:11434/v1".into()),
                context_window: Some(8192),
                api_key_env: None,
                enabled: true,
                harness: None,
                input_cost_per_1m: 0.0,
                output_cost_per_1m: 0.0,
            },
            "local-operator",
            1,
        )
        .unwrap();
}

fn llm(id: &str) -> Value {
    json!({"id": id, "kind": "llm",
           "model": {"provider_id": "cloud", "prompt": "Hi", "output_field": id}})
}

fn edge(from: &str, to: &str) -> Value {
    json!({"from": from, "from_port": "main", "to": to, "to_port": "main"})
}

/// start → first (llm) → second (llm), with the given ceilings.
fn two_model_steps(limits: Value) -> Value {
    json!({
        "schema_version": 26, "id": "capped", "name": "Capped",
        "nodes": [{"id": "start", "kind": "manual"}, llm("first"), llm("second")],
        "edges": [edge("start", "first"), edge("first", "second")],
        "limits": limits
    })
}

fn publish(store: &mut SqliteStore, workflow: Value) -> i64 {
    let id = workflow["id"].as_str().unwrap().to_owned();
    let expected_revision = WorkflowStore::revision(store, &id, None)
        .ok()
        .map(|current| current.revision);
    store
        .publish(Publication {
            workflow: serde_json::from_value(workflow).unwrap(),
            expected_revision,
            version_note: None,
        })
        .unwrap();
    WorkflowStore::revision(store, &id, None).unwrap().revision
}

fn start(store: &mut SqliteStore, workflow_id: &str, now: i64) -> i64 {
    store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: workflow_id.into(),
                revision: None,
                idempotency_key: None,
                input: serde_json::Map::new(),
            },
            now,
        )
        .unwrap()
        .run_id
}

fn spend(claim: &Claim, prompt: u64, completion: u64, refused: Option<LimitKind>) -> StepSpend {
    StepSpend {
        run_id: claim.run_id,
        node_id: claim.node.id.clone(),
        epoch: claim.epoch,
        calls: 1,
        prompt_tokens: prompt,
        completion_tokens: completion,
        cost_usd: 0.25,
        refused,
    }
}

/// Runs the trigger step and returns the claim of the first model step.
fn at_first_model_step(store: &mut SqliteStore, run: i64) -> Claim {
    let trigger = store.claim("w", 100).unwrap().unwrap();
    assert_eq!(trigger.run_id, run);
    store.finish(&trigger, &trigger.input, 100).unwrap();
    store.claim("w", 101).unwrap().unwrap()
}

fn step<'a>(view: &'a reddington::model::RunView, node: &str) -> &'a reddington::model::StepView {
    view.steps.iter().find(|step| step.node_id == node).unwrap()
}

fn event_kinds(path: &Database, run: i64) -> Vec<String> {
    raw(path)
        .prepare("SELECT kind FROM events WHERE run_id=?1 ORDER BY sequence")
        .unwrap()
        .query_map([run], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

/// A run that reached its token ceiling in one step is not handed its next
/// model step: the step carries the ceiling's code, the run is dead-lettered,
/// and what was spent is on record.
#[test]
fn a_run_at_its_token_ceiling_gets_no_further_model_step() {
    let path = Database::new();
    let mut store = path.open();
    provider(&mut store);
    publish(&mut store, two_model_steps(json!({"max_tokens": 50})));
    let run = start(&mut store, "capped", 1);
    let first = at_first_model_step(&mut store, run);
    assert_eq!(first.budget.limits.max_tokens, Some(50));
    assert_eq!(first.budget.tokens, 0);

    store.set_step_spend(Some(spend(&first, 30, 30, None)));
    store.finish(&first, &first.input, 102).unwrap();
    store.set_step_spend(None);

    // 60 tokens are spent: the second model step is refused at the queue.
    assert!(store.claim("w", 103).unwrap().is_none());
    let view = ExecutionQueue::run(&store, run).unwrap();
    assert_eq!(view.state, "dead_letter");
    assert_eq!(step(&view, "first").state, "succeeded");
    assert_eq!(step(&view, "second").state, "dead_letter");
    assert_eq!(
        step(&view, "second").failure.as_deref(),
        Some("run_limit_tokens")
    );
    assert_eq!(step(&view, "second").attempt, 0, "the step never ran");

    let limits = store.run_limits_view(run).unwrap();
    assert_eq!(limits.stopped_by, Some(LimitKind::Tokens));
    assert_eq!(limits.spent.tokens, 60);
    assert_eq!(limits.spent.model_calls, 1);
    assert_eq!(limits.limits.max_tokens, Some(50));
    let kinds = event_kinds(&path, run);
    let stop = kinds
        .iter()
        .position(|kind| kind == "run.limit_exceeded")
        .unwrap();
    assert_eq!(kinds.last().map(String::as_str), Some("run.dead_letter"));
    assert!(stop < kinds.len() - 1);
}

/// A node may turn a refused model call into some output of its own (an agent
/// falls back to a local reply, a router tries the next provider). The run
/// stops all the same: a step in which a call was refused did not do its work.
#[test]
fn a_step_with_a_refused_call_stops_the_run_whatever_the_node_returned() {
    let path = Database::new();
    let mut store = path.open();
    provider(&mut store);
    publish(&mut store, two_model_steps(json!({"max_cost_usd": 0.2})));
    let run = start(&mut store, "capped", 1);
    let first = at_first_model_step(&mut store, run);

    store.set_step_spend(Some(spend(&first, 5, 5, Some(LimitKind::Cost))));
    store.finish(&first, &first.input, 102).unwrap();
    store.set_step_spend(None);

    let view = ExecutionQueue::run(&store, run).unwrap();
    assert_eq!(view.state, "dead_letter");
    assert_eq!(
        step(&view, "first").failure.as_deref(),
        Some("run_limit_cost")
    );
    assert_eq!(
        step(&view, "first").output,
        None,
        "the node's fallback output is not kept"
    );
    assert_eq!(step(&view, "second").state, "cancelled");
    let limits = store.run_limits_view(run).unwrap();
    assert_eq!(limits.stopped_by, Some(LimitKind::Cost));
    assert!((limits.spent.cost_usd - 0.25).abs() < 1e-9);
}

/// A ceiling ends the run even on a node that retries every failure and
/// continues on error: neither setting can be used to spend past a ceiling.
#[test]
fn a_ceiling_is_never_retried_and_never_routed_around() {
    let path = Database::new();
    let mut store = path.open();
    provider(&mut store);
    let mut workflow = two_model_steps(json!({"max_tokens": 10}));
    workflow["nodes"][1]["retry"] = json!({"max_retries": 3, "backoff_ms": 0});
    workflow["nodes"][1]["on_error"] = json!("continue");
    publish(&mut store, workflow.clone());

    // Control: any other failure of that node is retried.
    let run = start(&mut store, "capped", 1);
    let first = at_first_model_step(&mut store, run);
    store.fail(&first, Failure::InvalidOutput, 102).unwrap();
    let view = ExecutionQueue::run(&store, run).unwrap();
    assert_eq!(view.state, "running");
    assert_eq!(step(&view, "first").state, "ready");
    store.cancel(run, 103).unwrap();

    let run = start(&mut store, "capped", 20);
    let first = at_first_model_step(&mut store, run);
    store
        .fail(&first, Failure::LimitExceeded(LimitKind::Tokens), 102)
        .unwrap();
    let view = ExecutionQueue::run(&store, run).unwrap();
    assert_eq!(view.state, "dead_letter");
    assert_eq!(step(&view, "first").state, "dead_letter");
    assert_eq!(
        step(&view, "first").failure.as_deref(),
        Some("run_limit_tokens")
    );
    assert_eq!(step(&view, "second").state, "cancelled");

    // The same when the node reports some other failure after a refused call.
    let run = start(&mut store, "capped", 30);
    let first = at_first_model_step(&mut store, run);
    store.set_step_spend(Some(spend(&first, 4, 4, Some(LimitKind::Tokens))));
    store.fail(&first, Failure::Transient, 102).unwrap();
    store.set_step_spend(None);
    let view = ExecutionQueue::run(&store, run).unwrap();
    assert_eq!(view.state, "dead_letter");
    assert_eq!(
        step(&view, "first").failure.as_deref(),
        Some("run_limit_tokens")
    );
}

/// Reaching the token ceiling does not fail work that needs no model: the
/// steps after it that spend nothing still run, and the run succeeds.
#[test]
fn steps_that_spend_nothing_finish_after_the_ceiling_is_reached() {
    let path = Database::new();
    let mut store = path.open();
    provider(&mut store);
    publish(
        &mut store,
        json!({
            "schema_version": 26, "id": "capped", "name": "Capped",
            "nodes": [{"id": "start", "kind": "manual"}, llm("first"),
                      {"id": "wrap", "kind": "set", "fields": {"done": true}}],
            "edges": [edge("start", "first"), edge("first", "wrap")],
            "limits": {"max_tokens": 50}
        }),
    );
    let run = start(&mut store, "capped", 1);
    let first = at_first_model_step(&mut store, run);
    store.set_step_spend(Some(spend(&first, 40, 40, None)));
    store.finish(&first, &first.input, 102).unwrap();
    store.set_step_spend(None);

    let wrap = store.claim("w", 103).unwrap().unwrap();
    assert_eq!(wrap.node.id, "wrap");
    assert_eq!(wrap.budget.tokens, 80);
    store.finish(&wrap, &wrap.input, 104).unwrap();
    let view = ExecutionQueue::run(&store, run).unwrap();
    assert_eq!(view.state, "succeeded");
    assert_eq!(store.run_limits_view(run).unwrap().stopped_by, None);
}

/// The step ceiling counts every execution, retries included, and stops any
/// kind of step.
#[test]
fn the_step_ceiling_counts_retries() {
    let path = Database::new();
    let mut store = path.open();
    provider(&mut store);
    publish(&mut store, two_model_steps(json!({"max_steps": 2})));
    let run = start(&mut store, "capped", 1);
    let first = at_first_model_step(&mut store, run);
    // Two executions made (trigger, first). The retry would be the third.
    store.fail(&first, Failure::Transient, 102).unwrap();
    assert_eq!(
        step(&ExecutionQueue::run(&store, run).unwrap(), "first").state,
        "ready"
    );
    assert!(store.claim("w", 60_000).unwrap().is_none());
    let view = ExecutionQueue::run(&store, run).unwrap();
    assert_eq!(view.state, "dead_letter");
    assert_eq!(
        step(&view, "first").failure.as_deref(),
        Some("run_limit_steps")
    );
    let limits = store.run_limits_view(run).unwrap();
    assert_eq!(limits.stopped_by, Some(LimitKind::Steps));
    assert_eq!(limits.spent.steps, 2);
}

/// Spend handed over for another attempt is not stored with this one, and a
/// worker that lost its lease stores nothing at all.
#[test]
fn spend_is_stored_only_for_the_attempt_that_settles() {
    let path = Database::new();
    let mut store = path.open();
    provider(&mut store);
    publish(&mut store, two_model_steps(json!({"max_tokens": 1_000})));
    let run = start(&mut store, "capped", 1);
    let first = at_first_model_step(&mut store, run);

    // Spend named for an older attempt of the same step.
    let mut stale = spend(&first, 400, 400, Some(LimitKind::Tokens));
    stale.epoch -= 1;
    store.set_step_spend(Some(stale));
    store.finish(&first, &first.input, 102).unwrap();
    store.set_step_spend(None);
    assert_eq!(ExecutionQueue::run(&store, run).unwrap().state, "running");
    assert_eq!(store.run_limits_view(run).unwrap().spent.tokens, 0);

    // A worker whose lease was taken over cannot settle, so it stores no spend.
    let second = store.claim("w-old", 103).unwrap().unwrap();
    let taken = store.claim("w-new", second.deadline_ms).unwrap().unwrap();
    assert!(taken.epoch > second.epoch);
    store.set_step_spend(Some(spend(&second, 900, 900, None)));
    assert_eq!(
        store.finish(&second, &second.input, second.deadline_ms + 1),
        Err(Error::StaleLease)
    );
    store.set_step_spend(None);
    assert_eq!(store.run_limits_view(run).unwrap().spent.tokens, 0);

    // A step dropped on a cancel still stores what its calls cost.
    store
        .record_step_spend(&spend(&taken, 7, 8, None), 200)
        .unwrap();
    store
        .record_step_spend(&spend(&taken, 7, 8, None), 201)
        .unwrap();
    let spent = store.run_limits_view(run).unwrap().spent;
    assert_eq!(
        (spent.tokens, spent.model_calls),
        (15, 1),
        "the same attempt is stored once"
    );
}

/// What a run's sub-workflow runs spend counts against the run's own ceiling.
#[test]
fn sub_workflow_spend_counts_against_the_parent() {
    let path = Database::new();
    let mut store = path.open();
    provider(&mut store);
    publish(&mut store, two_model_steps(json!({"max_tokens": 100})));
    let parent = start(&mut store, "capped", 1);
    let child = start(&mut store, "capped", 2);
    let grandchild = start(&mut store, "capped", 3);
    raw(&path)
        .execute_batch(&format!(
            "INSERT INTO workflow_subworkflow_children(parent_run_id,node_id,epoch,child_run_id,depth,state,created_ms)
               VALUES({parent},'first',1,{child},1,'resumed',1),({child},'first',1,{grandchild},2,'resumed',1);
             INSERT INTO run_model_spend(run_id,node_id,epoch,calls,prompt_tokens,completion_tokens,cost_usd,updated_ms)
               VALUES({child},'first',1,2,30,30,0.0,1),({grandchild},'first',1,1,25,25,0.0,1);"
        ))
        .unwrap();
    let spent = store.run_limits_view(parent).unwrap().spent;
    assert_eq!((spent.tokens, spent.model_calls), (110, 3));
    assert_eq!(store.run_limits_view(child).unwrap().spent.tokens, 110);
    assert_eq!(store.run_limits_view(grandchild).unwrap().spent.tokens, 50);

    // The parent is over its ceiling through its children alone.
    let mut claimed = Vec::new();
    while let Some(claim) = store.claim("w", 100).unwrap() {
        if claim.node.kind == reddington::model::NodeKind::Llm {
            claimed.push(claim.run_id);
        }
        store.finish(&claim, &claim.input, 100).unwrap();
    }
    assert!(
        !claimed.contains(&parent),
        "the parent's model step was refused"
    );
    let view = ExecutionQueue::run(&store, parent).unwrap();
    assert_eq!(
        step(&view, "first").failure.as_deref(),
        Some("run_limit_tokens")
    );
}

/// Ceilings outside their range are refused when the workflow is saved, and
/// a workflow without `limits` is saved and read back exactly as before.
#[test]
fn limits_are_validated_and_optional_in_the_document() {
    let path = Database::new();
    let mut store = path.open();
    provider(&mut store);
    for bad in [
        json!({"max_tokens": 0}),
        json!({"max_cost_usd": -1.0}),
        json!({"max_steps": 100_001}),
    ] {
        let workflow: reddington::model::Workflow =
            serde_json::from_value(two_model_steps(bad.clone())).unwrap();
        assert!(
            matches!(
                store.publish(Publication {
                    workflow,
                    expected_revision: None,
                    version_note: None
                }),
                Err(Error::Invalid(_))
            ),
            "{bad}"
        );
    }
    assert!(
        serde_json::from_value::<reddington::model::Workflow>(two_model_steps(
            json!({"max_tokens": 5, "max_tools": 1})
        ))
        .is_err(),
        "unknown ceilings are refused, not ignored"
    );

    let mut plain = two_model_steps(json!(null));
    plain.as_object_mut().unwrap().remove("limits");
    publish(&mut store, plain);
    let saved = WorkflowStore::revision(&store, "capped", None)
        .unwrap()
        .workflow;
    assert_eq!(saved.limits, None);
    assert!(
        serde_json::to_value(&saved)
            .unwrap()
            .get("limits")
            .is_none()
    );
    let run = start(&mut store, "capped", 1);
    let first = at_first_model_step(&mut store, run);
    assert!(first.budget.limits.is_empty());
}

fn passing(test_ids: &[&str]) -> Vec<WorkflowTestCaseResult> {
    test_ids
        .iter()
        .map(|id| WorkflowTestCaseResult {
            test_id: (*id).to_owned(),
            name: (*id).to_owned(),
            passed: true,
            run_id: None,
            latency_ms: 1,
            assertions: Vec::new(),
            error: None,
        })
        .collect()
}

fn draft(require_tests: Option<bool>) -> PublishDraft {
    serde_json::from_value(json!({
        "slug": "capped", "title": "Capped", "require_tests": require_tests
    }))
    .unwrap()
}

fn add_test(store: &mut SqliteStore, name: &str, now: i64) -> String {
    let draft: WorkflowTestDraft =
        serde_json::from_value(json!({"name": name, "assertions": [{"type": "status_ok"}]}))
            .unwrap();
    store.create_workflow_test("capped", draft, now).unwrap().id
}

/// A published workflow held to its tests runs the newest revision whose
/// whole suite passed. Saving a new revision does not put it in front of
/// callers until its tests pass, and a failing or partial run changes nothing.
#[test]
fn a_gated_app_serves_the_newest_revision_that_passed_its_tests() {
    let path = Database::new();
    let mut store = path.open();
    provider(&mut store);
    let first = publish(&mut store, two_model_steps(json!({"max_tokens": 1_000})));

    // No tests: the gate cannot be turned on, and says why.
    let refused = store.publish_workflow_app("capped", draft(Some(true)), 10);
    assert!(
        matches!(&refused, Err(Error::Conflict(reason)) if reason.contains("has no tests")),
        "{refused:?}"
    );
    let smoke = add_test(&mut store, "smoke", 20);
    let edge_case = add_test(&mut store, "edge case", 20);
    let refused = store.publish_workflow_app("capped", draft(Some(true)), 21);
    assert!(
        matches!(&refused, Err(Error::Conflict(reason)) if reason.contains("no revision has passed")),
        "{refused:?}"
    );
    // Without the gate the app publishes and runs the newest revision.
    let app = store
        .publish_workflow_app("capped", draft(None), 22)
        .unwrap();
    assert!(!app.require_tests);
    assert_eq!(store.published_revision(&app).unwrap(), None);

    // A run of half the suite, and a run that recorded no revision, do not count.
    store
        .save_workflow_test_run("default", "capped", &passing(&[&smoke]), 1, Some(first), 30)
        .unwrap();
    store
        .save_workflow_test_run(
            "default",
            "capped",
            &passing(&[&smoke, &edge_case]),
            1,
            None,
            31,
        )
        .unwrap();
    assert_eq!(
        store
            .release_gate("capped", "default")
            .unwrap()
            .tested_revision,
        None
    );
    // The whole suite passes on revision 1: the gate can be turned on.
    store
        .save_workflow_test_run(
            "default",
            "capped",
            &passing(&[&smoke, &edge_case]),
            1,
            Some(first),
            32,
        )
        .unwrap();
    let app = store
        .publish_workflow_app("capped", draft(Some(true)), 33)
        .unwrap();
    assert!(app.require_tests);
    assert_eq!(store.published_revision(&app).unwrap(), Some(first));

    // A new revision is saved. Callers stay on the tested one.
    let second = publish(&mut store, two_model_steps(json!({"max_tokens": 2_000})));
    assert!(second > first);
    let gate = store.release_gate("capped", "default").unwrap();
    assert_eq!(
        (
            gate.latest_revision,
            gate.tested_revision,
            gate.served_revision
        ),
        (second, Some(first), Some(first))
    );
    assert!(gate.reason.as_deref().unwrap().contains("has not passed"));
    let admitted = store
        .submit_published_run(&app, serde_json::Map::new(), 40)
        .unwrap();
    assert_eq!(
        ExecutionQueue::run(&store, admitted.run_id)
            .unwrap()
            .revision,
        first
    );

    // The new revision fails a test: nothing changes.
    let mut failing = passing(&[&smoke, &edge_case]);
    failing[1].passed = false;
    store
        .save_workflow_test_run("default", "capped", &failing, 1, Some(second), 41)
        .unwrap();
    assert_eq!(store.published_revision(&app).unwrap(), Some(first));

    // It passes: callers move to it.
    store
        .save_workflow_test_run(
            "default",
            "capped",
            &passing(&[&smoke, &edge_case]),
            1,
            Some(second),
            42,
        )
        .unwrap();
    let gate = store.release_gate("capped", "default").unwrap();
    assert_eq!(gate.served_revision, Some(second));
    assert_eq!(gate.reason, None);

    // Republishing without naming the gate keeps it on.
    let app = store
        .publish_workflow_app("capped", draft(None), 43)
        .unwrap();
    assert!(app.require_tests);

    // A test is edited: results from before the edit no longer vouch for
    // any revision, so calls are refused until the suite is run again.
    let update: WorkflowTestUpdate = serde_json::from_value(json!({"name": "smoke v2"})).unwrap();
    store
        .update_workflow_test("capped", &smoke, "default", update, 50)
        .unwrap();
    let gate = store.release_gate("capped", "default").unwrap();
    assert_eq!((gate.tested_revision, gate.served_revision), (None, None));
    let refused = store.submit_published_run(&app, serde_json::Map::new(), 51);
    assert!(matches!(refused, Err(Error::Conflict(_))), "{refused:?}");
    // Turning the gate off serves the newest revision again.
    let app = store
        .publish_workflow_app("capped", draft(Some(false)), 52)
        .unwrap();
    assert_eq!(store.published_revision(&app).unwrap(), None);
}

/// The history keep time does not remove the test runs a gate depends on.
#[test]
fn retention_keeps_the_test_runs_of_a_gated_workflow() {
    const DAY: i64 = 86_400_000;
    const NOW: i64 = 1_800_000_000_000;
    let path = Database::new();
    let mut store = path.open();
    provider(&mut store);
    let revision = publish(&mut store, two_model_steps(json!({"max_steps": 10})));
    let old = NOW - 400 * DAY;
    let smoke = add_test(&mut store, "smoke", old);
    store
        .save_workflow_test_run(
            "default",
            "capped",
            &passing(&[&smoke]),
            1,
            Some(revision),
            old,
        )
        .unwrap();
    raw(&path)
        .execute(
            "INSERT INTO workflow_test_runs(id,workspace_id,workflow_id,total,passed,failed,duration_ms,results_json,created_at)
             VALUES('other-run','default','another',1,1,0,1,'[]',?1)",
            [old],
        )
        .unwrap();
    let app = store
        .publish_workflow_app("capped", draft(Some(true)), old + 1)
        .unwrap();
    let policy = reddington::history_retention::Policy::from_days(None, Some(30), None);
    store.purge_history(NOW, &policy, 2_000).unwrap();
    let left: Vec<String> = raw(&path)
        .prepare("SELECT workflow_id FROM workflow_test_runs")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(left, ["capped"], "only the ungated workflow's old run went");
    assert_eq!(store.published_revision(&app).unwrap(), Some(revision));
}

/// A version 60 database gains the spend table and the two gate columns, and
/// what it held is unchanged: apps stay ungated, old test runs have no revision.
#[test]
fn a_version_60_database_is_upgraded_in_place() {
    let path = Database::new();
    {
        let mut store = path.open();
        provider(&mut store);
        publish(&mut store, two_model_steps(json!({"max_steps": 10})));
        store
            .publish_workflow_app("capped", draft(None), 5)
            .unwrap();
    }
    raw(&path)
        .execute_batch(
            "DROP TABLE run_model_spend;
             CREATE TABLE apps_v60 AS SELECT id,workflow_id,workspace_id,slug,title,description,mode,
                 input_schema_json,auth_env_var,enabled,invocation_count,last_invoked_at,created_at,updated_at
               FROM published_apps;
             DROP TABLE published_apps;
             ALTER TABLE apps_v60 RENAME TO published_apps;
             CREATE TABLE runs_v60 AS SELECT id,workspace_id,workflow_id,total,passed,failed,duration_ms,
                 results_json,created_at FROM workflow_test_runs;
             DROP TABLE workflow_test_runs;
             ALTER TABLE runs_v60 RENAME TO workflow_test_runs;
             INSERT INTO workflow_test_runs VALUES('legacy','default','capped',1,1,0,1,'[]',9);
             PRAGMA user_version=60;",
        )
        .unwrap();
    let mut store = path.open();
    let version: i64 = raw(&path)
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, super::CURRENT_SCHEMA_VERSION);
    let apps = store.list_published_apps("default").unwrap();
    assert_eq!(apps.len(), 1);
    assert!(!apps[0].require_tests);
    let runs = store
        .list_workflow_test_runs("capped", "default", 10)
        .unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].revision, None);
    let run = start(&mut store, "capped", 20);
    assert_eq!(store.run_limits_view(run).unwrap().spent.tokens, 0);
}

fn month_limit(store: &mut SqliteStore, limit: f64, enforce: bool) {
    store
        .put_workspace_budget(
            "default",
            reddington::studio_budget::BudgetDraft {
                monthly_limit_usd: limit,
                warn_at_pct: 80.0,
                enforce: Some(enforce),
                monthly_run_limit: None,
            },
            1,
        )
        .unwrap();
}

/// Phase 162. A workspace whose month has spent its enforced limit is not
/// handed a model step: the step never runs, which is what tells this
/// refusal at the queue from the one inside a running step.
#[test]
fn a_workspace_at_its_monthly_limit_is_handed_no_model_step() {
    let path = Database::new();
    let mut store = path.open();
    provider(&mut store);
    publish(&mut store, two_model_steps(json!({"max_steps": 50})));
    month_limit(&mut store, 0.2, true);
    let run = start(&mut store, "capped", 1);
    let first = at_first_model_step(&mut store, run);
    // Nothing is spent yet: the step is handed out with what the month has left.
    assert_eq!(first.budget.month_left_usd, Some(0.2));

    // The step's calls came to $0.25 (`spend`), past the month's $0.20.
    store.set_step_spend(Some(spend(&first, 30, 30, None)));
    store.finish(&first, &first.input, 102).unwrap();
    store.set_step_spend(None);

    assert!(store.claim("w", 103).unwrap().is_none());
    let view = ExecutionQueue::run(&store, run).unwrap();
    assert_eq!(view.state, "dead_letter");
    assert_eq!(step(&view, "first").state, "succeeded");
    assert_eq!(step(&view, "second").state, "dead_letter");
    assert_eq!(
        step(&view, "second").failure.as_deref(),
        Some("run_limit_month_budget")
    );
    assert_eq!(step(&view, "second").attempt, 0, "the step never ran");
    let limits = store.run_limits_view(run).unwrap();
    assert_eq!(limits.stopped_by, Some(LimitKind::MonthBudget));

    // A new run of the same workspace gets its trigger step, and no model step.
    let next = start(&mut store, "capped", 104);
    let trigger = store.claim("w", 105).unwrap().unwrap();
    assert_eq!((trigger.run_id, trigger.node.id.as_str()), (next, "start"));
    assert_eq!(
        trigger.budget.month_left_usd, None,
        "not asked for a step that calls no model"
    );
    store.finish(&trigger, &trigger.input, 105).unwrap();
    assert!(store.claim("w", 106).unwrap().is_none());
    let view = ExecutionQueue::run(&store, next).unwrap();
    assert_eq!(
        step(&view, "first").failure.as_deref(),
        Some("run_limit_month_budget")
    );
    assert_eq!(step(&view, "first").attempt, 0);

    // The same budget set to report only: the next run's model step is handed out.
    month_limit(&mut store, 0.2, false);
    let free = start(&mut store, "capped", 107);
    let trigger = store.claim("w", 108).unwrap().unwrap();
    store.finish(&trigger, &trigger.input, 108).unwrap();
    let model = store.claim("w", 109).unwrap().unwrap();
    assert_eq!((model.run_id, model.node.id.as_str()), (free, "first"));
    assert_eq!(model.budget.month_left_usd, None);
}

/// Phase 162, after review. A run that began in January, waited for a person
/// over the end of the month and went on in February spends February's
/// limit: the month is charged when a spend is written, not when its run
/// began. The clock is the one the test passes; no provider is called.
#[test]
fn a_run_that_waited_over_the_end_of_the_month_spends_the_new_months_limit() {
    use reddington::workflow_human_input::{HumanTaskQuery, HumanTaskResponse};
    const HOUR: i64 = 3_600_000;
    // 2027-02-01T00:00:00Z.
    const FEBRUARY: i64 = 1_801_440_000_000;
    assert_eq!(
        reddington::datetime::month_start_ms(FEBRUARY + HOUR),
        FEBRUARY
    );
    let january = reddington::datetime::month_start_ms(FEBRUARY - HOUR);
    assert!(january < FEBRUARY);

    let path = Database::new();
    let mut store = path.open();
    provider(&mut store);
    publish(
        &mut store,
        json!({
            "schema_version": 26, "id": "capped", "name": "Capped",
            "nodes": [
                {"id": "start", "kind": "manual"}, llm("first"),
                {"id": "ask", "kind": "human_input", "human_input": {
                    "title": "Go on?", "instructions": "Answer to go on.",
                    "require_decision": true, "on_reject": "cancel",
                    "fields": [{"key": "notes", "label": "Notes", "field_type": "text", "required": false}]
                }},
                llm("second"), llm("third")
            ],
            "edges": [edge("start", "first"), edge("first", "ask"), edge("ask", "second"), edge("second", "third")],
            "limits": {"max_steps": 50}
        }),
    );
    month_limit(&mut store, 0.4, true);
    let month = |at: i64| -> f64 {
        raw(&path)
            .query_row(
                "SELECT COALESCE(SUM(cost_usd),0.0) FROM workspace_month_spend
                 WHERE workspace_id='default' AND month_start_ms=?1",
                [at],
                |row| row.get(0),
            )
            .unwrap()
    };
    let near = |found: f64, expected: f64| (found - expected).abs() < 1e-9;

    // 31 January, 23:00: the run begins and its first model step spends $0.25 of the $0.40.
    let eve = FEBRUARY - HOUR;
    let run = start(&mut store, "capped", eve);
    let trigger = store.claim("w", eve + 1).unwrap().unwrap();
    store.finish(&trigger, &trigger.input, eve + 1).unwrap();
    let first = store.claim("w", eve + 2).unwrap().unwrap();
    assert_eq!(first.node.id, "first");
    assert_eq!(first.budget.month_left_usd, Some(0.4));
    store.set_step_spend(Some(spend(&first, 30, 30, None)));
    store.finish(&first, &first.input, eve + 3).unwrap();
    store.set_step_spend(None);
    assert!(near(month(january), 0.25) && month(FEBRUARY) == 0.0);

    // It waits for a person (the step is handed out, and held open instead of ended), and is
    // answered on 1 February.
    let ask = store.claim("w", eve + 4).unwrap().unwrap();
    assert_eq!(ask.node.id, "ask");
    store.finish(&ask, &ask.input, eve + 5).unwrap();
    assert!(store.claim("w", eve + 6).unwrap().is_none());
    assert_eq!(
        ExecutionQueue::run(&store, run).unwrap().state,
        "waiting_human"
    );
    let morning = FEBRUARY + HOUR;
    let tasks = store
        .list_human_tasks(&HumanTaskQuery {
            workspace_id: None,
            status: None,
            run_id: Some(run),
            limit: None,
        })
        .unwrap();
    assert_eq!(tasks.len(), 1);
    store
        .respond_human_task(
            &tasks[0].id,
            HumanTaskResponse {
                decision: "approve".into(),
                values: serde_json::Map::new(),
                comment: None,
            },
            morning,
        )
        .unwrap();

    // The new month has spent nothing, whatever January spent: the step is handed out with all of it.
    let second = store.claim("w", morning + 1).unwrap().unwrap();
    assert_eq!((second.run_id, second.node.id.as_str()), (run, "second"));
    assert_eq!(second.budget.month_left_usd, Some(0.4));
    store.set_step_spend(Some(spend(&second, 30, 30, None)));
    store.finish(&second, &second.input, morning + 2).unwrap();
    store.set_step_spend(None);
    // What the January run spends now is February's: $0.25 of it, and January's stays as it was.
    assert!(near(month(FEBRUARY), 0.25) && near(month(january), 0.25));
    let third = store.claim("w", morning + 3).unwrap().unwrap();
    assert_eq!(third.node.id, "third");
    assert!(
        third
            .budget
            .month_left_usd
            .is_some_and(|left| near(left, 0.15))
    );
    store.set_step_spend(Some(spend(&third, 30, 30, None)));
    store.finish(&third, &third.input, morning + 4).unwrap();
    store.set_step_spend(None);
    assert_eq!(ExecutionQueue::run(&store, run).unwrap().state, "succeeded");
    assert!(near(month(FEBRUARY), 0.5) && near(month(january), 0.25));

    // February's limit was spent by the run that began in January: a run begun in February gets no model step.
    let next = start(&mut store, "capped", morning + 5);
    let trigger = store.claim("w", morning + 6).unwrap().unwrap();
    assert_eq!((trigger.run_id, trigger.node.id.as_str()), (next, "start"));
    store.finish(&trigger, &trigger.input, morning + 6).unwrap();
    assert!(store.claim("w", morning + 7).unwrap().is_none());
    let view = ExecutionQueue::run(&store, next).unwrap();
    assert_eq!(view.state, "dead_letter");
    assert_eq!(
        step(&view, "first").failure.as_deref(),
        Some("run_limit_month_budget")
    );
    assert_eq!(step(&view, "first").attempt, 0, "the step never ran");

    // March begins with the whole limit again.
    let march = reddington::datetime::month_start_ms(FEBRUARY + 30 * 24 * HOUR) + HOUR;
    let later = start(&mut store, "capped", march);
    let trigger = store.claim("w", march + 1).unwrap().unwrap();
    store.finish(&trigger, &trigger.input, march + 1).unwrap();
    let model = store.claim("w", march + 2).unwrap().unwrap();
    assert_eq!((model.run_id, model.node.id.as_str()), (later, "first"));
    assert_eq!(model.budget.month_left_usd, Some(0.4));
}
