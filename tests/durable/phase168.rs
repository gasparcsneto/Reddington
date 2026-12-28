//! One time zone for a whole workflow: its registered schedules and the
//! clock its steps read follow it, each where it names no zone of its own.
use super::Database;
use reddington::model::{Payload, Publication, Workflow};
use reddington::ports::WorkflowStore;
use reddington::sqlite::SqliteStore;
use reddington::studio_triggers::TriggerPatch;
use reddington::workflow_zone::VARS_KEY;
use serde_json::{Value, json};

const HOUR: i64 = 3_600_000;
/// 2027-01-04T00:00:00Z, a Monday; no zone used here changes its offset near it.
const MONDAY: i64 = 1_798_934_400_000;

fn document(id: &str, schedule: &str, zone: Option<&str>) -> Workflow {
    let mut workflow = json!({"schema_version": 9, "id": id, "name": id,
        "nodes": [{"id": "start", "kind": "trigger",
                "trigger": {"trigger_type": "schedule", "schedule": schedule}},
            {"id": "mark", "kind": "set", "fields": {"marked": true}}],
        "edges": [{"from": "start", "from_port": "main", "to": "mark", "to_port": "main"}]});
    if let Some(zone) = zone {
        workflow["time_zone"] = json!(zone);
    }
    serde_json::from_value(workflow).unwrap()
}

fn save(store: &mut SqliteStore, workflow: &Workflow) {
    store
        .publish(Publication {
            workflow: workflow.clone(),
            expected_revision: None,
            version_note: None,
        })
        .unwrap();
}

fn save_next(store: &mut SqliteStore, workflow: &Workflow) {
    let revision = WorkflowStore::revision(store, &workflow.id, None)
        .unwrap()
        .revision;
    store
        .publish(Publication {
            workflow: workflow.clone(),
            expected_revision: Some(revision),
            version_note: None,
        })
        .unwrap();
}

/// Saves the workflow and registers its trigger: the line and the next time.
fn registered(store: &mut SqliteStore, workflow: &Workflow, now: i64) -> (String, String, i64) {
    let triggers = store
        .sync_workflow_triggers("default", workflow, now)
        .unwrap();
    assert_eq!(triggers.len(), 1);
    let trigger = &triggers[0];
    (
        trigger.id.clone(),
        trigger.schedule_expr.clone().unwrap(),
        trigger.next_run_at.unwrap(),
    )
}

fn patch(schedule: &str) -> TriggerPatch {
    serde_json::from_value(json!({"schedule_expr": schedule})).unwrap()
}

#[test]
fn a_schedule_that_names_no_zone_is_registered_in_its_workflows() {
    let path = Database::new();
    let mut store = path.open();

    // Without the setting, nine is nine in UTC, and the line is as written.
    let plain = document("plain", "0 9 * * *", None);
    save(&mut store, &plain);
    let (_, line, next) = registered(&mut store, &plain, MONDAY);
    assert_eq!((line.as_str(), next), ("0 9 * * *", MONDAY + 9 * HOUR));

    // With it, nine is nine there: three hours later in São Paulo.
    let zoned = document("zoned", "0 9 * * *", Some("America/Sao_Paulo"));
    save(&mut store, &zoned);
    let (id, line, next) = registered(&mut store, &zoned, MONDAY);
    assert_eq!(line, "TZ=America/Sao_Paulo 0 9 * * *");
    assert_eq!(next, MONDAY + 12 * HOUR);

    // The slot after it is counted on the same clock.
    assert!(store.advance_schedule_trigger(&id, next, next).unwrap());
    let after = store.trigger_registration(&id).unwrap();
    assert_eq!(after.next_run_at, Some(next + 24 * HOUR));

    // Registered again, the line is written once, not twice.
    let (again, line, _) = registered(&mut store, &zoned, MONDAY);
    assert_eq!(
        (again, line.as_str()),
        (id.clone(), "TZ=America/Sao_Paulo 0 9 * * *")
    );

    // A line with its own zone keeps it (nine in Tokyo is this very
    // midnight, so the next one is a day on); one that follows no clock is
    // left alone.
    let own = document("own", "TZ=Asia/Tokyo 0 9 * * *", Some("America/Sao_Paulo"));
    save(&mut store, &own);
    let (_, line, next) = registered(&mut store, &own, MONDAY);
    assert_eq!(
        (line.as_str(), next),
        ("TZ=Asia/Tokyo 0 9 * * *", MONDAY + 24 * HOUR)
    );
    let every = document("every", "@every 15m", Some("America/Sao_Paulo"));
    save(&mut store, &every);
    let (_, line, next) = registered(&mut store, &every, MONDAY);
    assert_eq!((line.as_str(), next), ("@every 15m", MONDAY + 900_000));

    // A fixed offset is a zone too.
    let offset = document("offset", "30 18 * * *", Some("+05:30"));
    save(&mut store, &offset);
    let (_, line, next) = registered(&mut store, &offset, MONDAY);
    assert_eq!(
        (line.as_str(), next),
        ("TZ=+05:30 30 18 * * *", MONDAY + 13 * HOUR)
    );
}

#[test]
fn a_registered_schedule_keeps_the_zone_it_was_registered_with() {
    let path = Database::new();
    let mut store = path.open();
    let zoned = document("zoned", "0 9 * * *", Some("America/Sao_Paulo"));
    save(&mut store, &zoned);
    let (id, _, next) = registered(&mut store, &zoned, MONDAY);
    assert_eq!(next, MONDAY + 12 * HOUR);

    // A new line given to the registration takes the zone it was registered with.
    let patched = store
        .patch_trigger(&id, patch("30 7 * * *"), MONDAY)
        .unwrap();
    assert_eq!(
        patched.schedule_expr.as_deref(),
        Some("TZ=America/Sao_Paulo 30 7 * * *")
    );
    assert_eq!(patched.next_run_at, Some(MONDAY + 10 * HOUR + HOUR / 2));
    // One that names its own keeps it.
    let patched = store
        .patch_trigger(&id, patch("TZ=UTC 30 7 * * *"), MONDAY)
        .unwrap();
    assert_eq!(patched.schedule_expr.as_deref(), Some("TZ=UTC 30 7 * * *"));
    assert_eq!(patched.next_run_at, Some(MONDAY + 7 * HOUR + HOUR / 2));

    // A newer revision in another zone does not move what is registered,
    // as a newer schedule line would not; registering again does.
    let moved = document("zoned", "0 9 * * *", Some("Asia/Tokyo"));
    save_next(&mut store, &moved);
    let kept = store.trigger_registration(&id).unwrap();
    assert_eq!(kept.schedule_expr.as_deref(), Some("TZ=UTC 30 7 * * *"));
    let (same, line, next) = registered(&mut store, &moved, MONDAY);
    assert_eq!(same, id);
    assert_eq!(line, "TZ=Asia/Tokyo 0 9 * * *");
    // Nine on Monday in Tokyo was at midnight UTC: the next nine is a day on.
    assert_eq!(next, MONDAY + 24 * HOUR);

    // The setting taken away, the line is as written again.
    let plain = document("zoned", "0 9 * * *", None);
    save_next(&mut store, &plain);
    let (_, line, next) = registered(&mut store, &plain, MONDAY);
    assert_eq!((line.as_str(), next), ("0 9 * * *", MONDAY + 9 * HOUR));
}

#[test]
fn a_zone_no_host_knows_is_refused_when_the_workflow_is_saved() {
    let path = Database::new();
    let mut store = path.open();
    for bad in ["Nowhere/Missing", "../etc/passwd", "", " UTC", "+27:00"] {
        let mut workflow = serde_json::to_value(document("bad", "0 9 * * *", None)).unwrap();
        workflow["time_zone"] = json!(bad);
        let workflow: Workflow = serde_json::from_value(workflow).unwrap();
        let refused = store
            .publish(Publication {
                workflow,
                expected_revision: None,
                version_note: None,
            })
            .unwrap_err()
            .to_string();
        assert!(refused.contains("time_zone"), "{bad}: {refused}");
    }
    // A workflow without the setting is written without it.
    let plain = serde_json::to_value(document("plain", "0 9 * * *", None)).unwrap();
    assert_eq!(plain.get("time_zone"), None);
}

#[test]
fn with_no_run_in_hand_the_clock_is_the_one_of_the_newest_revision() {
    let path = Database::new();
    let mut store = path.open();
    let render = |store: &SqliteStore, id: &str, text: &str| {
        store
            .interpolate_workflow_text(id, text, &Payload::new())
            .unwrap()
    };

    let plain = document("plain", "0 9 * * *", None);
    save(&mut store, &plain);
    assert!(
        !store
            .vars_for_workflow("plain")
            .unwrap()
            .contains_key(VARS_KEY)
    );
    assert!(render(&store, "plain", "{{$now}}").ends_with('Z'));

    let zoned = document("zoned", "0 9 * * *", Some("+05:30"));
    save(&mut store, &zoned);
    let vars = store.vars_for_workflow("zoned").unwrap();
    assert_eq!(vars.get(VARS_KEY).map(String::as_str), Some("+05:30"));
    let now = render(&store, "zoned", "{{$now}}");
    assert!(now.ends_with("+05:30"), "{now}");
    // The same instant as the UTC reading, on another clock.
    let both = render(
        &store,
        "zoned",
        "{{$now | date: \"x\"}} {{$now | date_in: \"UTC\" | date: \"x\"}}",
    );
    let (zone_ms, utc_ms) = both.split_once(' ').unwrap();
    assert!((zone_ms.parse::<i64>().unwrap() - utc_ms.parse::<i64>().unwrap()).abs() < 5_000);
    // `$today` is the date on that clock, and what travels with the
    // variables is not a variable.
    let today = render(&store, "zoned", "{{$today}}");
    assert_eq!(
        today,
        render(&store, "zoned", "{{$now | date: \"yyyy-MM-dd\"}}")
    );
    assert_eq!(render(&store, "zoned", "[{{vars.$time_zone}}]"), "[]");
    // Two clocks more than a day apart never show the same date, so
    // `$today` is read on the workflow's clock and not on UTC's.
    save(&mut store, &document("east", "0 9 * * *", Some("+13:00")));
    save(&mut store, &document("west", "0 9 * * *", Some("-11:30")));
    let dates = |store: &SqliteStore| {
        (
            render(store, "east", "{{$today}} {{$now | date: \"yyyy-MM-dd\"}}"),
            render(store, "west", "{{$today}} {{$now | date: \"yyyy-MM-dd\"}}"),
        )
    };
    let (mut east, mut west) = dates(&store);
    // Read again if midnight passed on one of the clocks between two tokens.
    if east.split_once(' ').is_some_and(|(a, b)| a != b)
        || west.split_once(' ').is_some_and(|(a, b)| a != b)
    {
        (east, west) = dates(&store);
    }
    let (east_today, east_now) = east.split_once(' ').unwrap();
    let (west_today, west_now) = west.split_once(' ').unwrap();
    assert_eq!(east_today, east_now);
    assert_eq!(west_today, west_now);
    assert_ne!(east_today, west_today);

    // With no run in hand, the newest revision decides: it is the one a
    // run started now would read.
    save_next(
        &mut store,
        &document("zoned", "0 9 * * *", Some("America/Sao_Paulo")),
    );
    assert!(render(&store, "zoned", "{{$now}}").ends_with("-03:00"));
    save_next(&mut store, &document("zoned", "0 9 * * *", None));
    assert!(render(&store, "zoned", "{{$now}}").ends_with('Z'));
    assert!(
        !store
            .vars_for_workflow("zoned")
            .unwrap()
            .contains_key(VARS_KEY)
    );
}

/// A run started on revision 1 goes on, and is replayed, on the clock of
/// revision 1, whatever revision 2 says; a run started on revision 2 reads
/// the clock of revision 2. Three ways a step reads its variables are walked:
/// by its claim (a `transform` step), inside the transaction that settles a
/// step (a person's task), and by workflow id inside a step in progress (how
/// the prompt of a model step and the request of an `http` step are filled).
///
/// The zones are given as offsets, which is also how a time is written.
fn a_run_keeps_its_clock(first: Option<&str>, second: Option<&str>) {
    use reddington::model::{Claim, StartRun};
    use reddington::ports::ExecutionQueue;
    use reddington::run_limits::StepSpend;
    use reddington::workflow_human_input::{HumanTaskQuery, HumanTaskResponse};

    let ends = |zone: Option<&str>| zone.unwrap_or("Z").to_owned();
    let (first_ends, second_ends) = (ends(first), ends(second));
    assert_ne!(first_ends, second_ends);
    let flow = |zone: Option<&str>| -> Workflow {
        let stamp = |id: &str| {
            json!({"id": id, "kind": "transform", "transform": {
                "operation": "template", "output_field": "stamp",
                "template": "{{$now}}|{{$now | date: \"x\"}}"}})
        };
        let mut workflow = json!({"schema_version": 26, "id": "flow", "name": "flow",
            "nodes": [{"id": "start", "kind": "manual"}, stamp("before"),
                {"id": "ask", "kind": "human_input", "human_input": {
                    "title": "At {{$now}}", "instructions": "Go on?",
                    "require_decision": true, "on_reject": "cancel",
                    "fields": [{"key": "notes", "label": "Notes", "field_type": "text", "required": false}]
                }},
                stamp("after")],
            "edges": [{"from": "start", "from_port": "main", "to": "before", "to_port": "main"},
                {"from": "before", "from_port": "main", "to": "ask", "to_port": "main"},
                {"from": "ask", "from_port": "main", "to": "after", "to_port": "main"}]});
        if let Some(zone) = zone {
            workflow["time_zone"] = json!(zone);
        }
        serde_json::from_value(workflow).unwrap()
    };
    let path = Database::new();
    let mut store = path.open();
    let mut now = MONDAY;
    let mut tick = || {
        now += 10;
        now
    };
    let start = |store: &mut SqliteStore, at: i64| {
        let run = store
            .submit(
                StartRun {
                    stop_after: None,
                    workflow_id: "flow".into(),
                    revision: None,
                    idempotency_key: None,
                    input: serde_json::Map::new(),
                },
                at,
            )
            .unwrap();
        (run.run_id, run.revision)
    };
    let claim = |store: &mut SqliteStore, run: i64, node: &str, at: i64| -> Claim {
        let claim = store.claim("w", at).unwrap().unwrap();
        assert_eq!((claim.run_id, claim.node.id.as_str()), (run, node));
        claim
    };
    // The trigger, then the first stamp: (the time as written, its instant).
    let stamp_before = |store: &mut SqliteStore, run: i64, at: i64| {
        let trigger = claim(store, run, "start", at);
        store.finish(&trigger, &trigger.input, at + 1).unwrap();
        let before = claim(store, run, "before", at + 2);
        store.execute_transform_claim(&before, at + 3).unwrap();
    };
    let stamp = |store: &SqliteStore, run: i64, node: &str| -> (String, i64) {
        let view = ExecutionQueue::run(store, run).unwrap();
        let step = view.steps.iter().find(|step| step.node_id == node).unwrap();
        let text = step.output.as_ref().unwrap()["stamp"].as_str().unwrap();
        let (written, instant) = text.split_once('|').unwrap();
        (written.to_owned(), instant.parse().unwrap())
    };
    // The person's task of the run: its id and its title.
    let asked = |store: &mut SqliteStore, run: i64, at: i64| {
        let ask = claim(store, run, "ask", at);
        store.finish(&ask, &ask.input, at + 1).unwrap();
        let tasks = store
            .list_human_tasks(&HumanTaskQuery {
                workspace_id: None,
                status: None,
                run_id: Some(run),
                limit: None,
            })
            .unwrap();
        assert_eq!(tasks.len(), 1);
        (tasks[0].id.clone(), tasks[0].title.clone())
    };
    let in_step = |run: i64| StepSpend {
        run_id: run,
        node_id: "after".into(),
        epoch: 1,
        calls: 0,
        prompt_tokens: 0,
        completion_tokens: 0,
        cost_usd: 0.0,
        refused: None,
    };
    let by_workflow = |store: &SqliteStore, id: &str| {
        store
            .interpolate_workflow_text(id, "{{$now}}", &Payload::new())
            .unwrap()
    };

    // Revision 1, and a run started on it that has taken its first step.
    save(&mut store, &flow(first));
    let (old, revision) = start(&mut store, tick());
    assert_eq!(revision, 1);
    stamp_before(&mut store, old, tick());
    let (before, before_ms) = stamp(&store, old, "before");
    assert!(before.ends_with(&first_ends), "{before}");

    // Revision 2, on another clock, before the run's next step.
    save_next(&mut store, &flow(second));
    assert_eq!(
        WorkflowStore::revision(&store, "flow", None)
            .unwrap()
            .revision,
        2
    );

    // The run goes on with the clock it started with: inside the
    // transaction that settles a step,
    let (task, title) = asked(&mut store, old, tick());
    assert!(title.ends_with(&first_ends), "{title}");
    // by workflow id while one of its steps is in progress,
    store.set_step_spend(Some(in_step(old)));
    assert!(by_workflow(&store, "flow").ends_with(&first_ends));
    assert_eq!(
        store
            .vars_for_workflow("flow")
            .unwrap()
            .get(VARS_KEY)
            .map(String::as_str),
        first
    );
    // (a step lends its clock to no other workflow,)
    save(&mut store, &document("other", "0 9 * * *", Some("+09:00")));
    assert!(by_workflow(&store, "other").ends_with("+09:00"));
    store.set_step_spend(None);
    // (and with no step in progress the answer is the newest revision's,)
    assert!(by_workflow(&store, "flow").ends_with(&second_ends));
    assert_eq!(
        store
            .vars_for_run(old)
            .unwrap()
            .get(VARS_KEY)
            .map(String::as_str),
        first
    );
    // and by its claim, after the person answered.
    store
        .respond_human_task(
            &task,
            HumanTaskResponse {
                decision: "approve".into(),
                values: serde_json::Map::new(),
                comment: None,
            },
            tick(),
        )
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    let at = tick();
    let after = claim(&mut store, old, "after", at);
    store.execute_transform_claim(&after, at + 1).unwrap();
    let (after, after_ms) = stamp(&store, old, "after");
    assert!(after.ends_with(&first_ends), "{after}");
    // What is kept is the zone, not the moment: the second stamp is later.
    assert!(after_ms > before_ms, "{before_ms} {after_ms}");
    let done = ExecutionQueue::run(&store, old).unwrap();
    assert_eq!((done.state.as_str(), done.revision), ("succeeded", 1));

    // A run started now is on revision 2 and reads its clock.
    let (new, revision) = start(&mut store, tick());
    assert_eq!(revision, 2);
    stamp_before(&mut store, new, tick());
    assert!(stamp(&store, new, "before").0.ends_with(&second_ends));
    let (_, title) = asked(&mut store, new, tick());
    assert!(title.ends_with(&second_ends), "{title}");
    store.set_step_spend(Some(in_step(new)));
    assert!(by_workflow(&store, "flow").ends_with(&second_ends));
    store.set_step_spend(None);

    // A replay of the first run runs revision 1 again, on its clock.
    let again = store.replay(old, tick()).unwrap();
    assert_eq!(again.revision, 1);
    stamp_before(&mut store, again.run_id, tick());
    let (replayed, replayed_ms) = stamp(&store, again.run_id, "before");
    assert!(replayed.ends_with(&first_ends), "{replayed}");
    assert!(replayed_ms >= after_ms);
    let (_, title) = asked(&mut store, again.run_id, tick());
    assert!(title.ends_with(&first_ends), "{title}");
    store.set_step_spend(Some(in_step(again.run_id)));
    assert!(by_workflow(&store, "flow").ends_with(&first_ends));
    store.set_step_spend(None);
    // The first run's own stamps are as they were written.
    assert_eq!(stamp(&store, old, "before").0, before);
}

#[test]
fn a_run_keeps_the_zone_of_the_revision_it_was_started_with() {
    a_run_keeps_its_clock(Some("+05:30"), Some("-03:00"));
}

/// A run started before its workflow named a zone stays on UTC.
#[test]
fn a_run_started_without_a_zone_stays_on_utc_when_a_later_revision_names_one() {
    a_run_keeps_its_clock(None, Some("-03:00"));
}

/// And one started with a zone keeps it when a later revision names none.
#[test]
fn a_run_started_with_a_zone_keeps_it_when_a_later_revision_names_none() {
    a_run_keeps_its_clock(Some("+09:30"), None);
}

/// A step that reads its variables inside the transaction that hands it
/// out (a person's task is written there) reads the same clock.
#[test]
fn a_task_for_a_person_is_written_on_the_clock_of_its_workflow() {
    use reddington::model::StartRun;
    use reddington::ports::ExecutionQueue;
    use reddington::workflow_human_input::HumanTaskQuery;

    let path = Database::new();
    let mut store = path.open();
    let asking = |id: &str, zone: Option<&str>| -> Workflow {
        let mut workflow = json!({"schema_version": 26, "id": id, "name": id,
            "nodes": [{"id": "start", "kind": "manual"},
                {"id": "ask", "kind": "human_input", "human_input": {
                    "title": "At {{$now}}", "instructions": "On {{$today}} [{{vars.$time_zone}}]",
                    "require_decision": true, "on_reject": "cancel",
                    "fields": [{"key": "notes", "label": "Notes", "field_type": "text", "required": false}]
                }}],
            "edges": [{"from": "start", "from_port": "main", "to": "ask", "to_port": "main"}]});
        if let Some(zone) = zone {
            workflow["time_zone"] = json!(zone);
        }
        serde_json::from_value(workflow).unwrap()
    };
    let task = |store: &mut SqliteStore, id: &str, now: i64| {
        let run = store
            .submit(
                StartRun {
                    stop_after: None,
                    workflow_id: id.into(),
                    revision: None,
                    idempotency_key: None,
                    input: serde_json::Map::new(),
                },
                now,
            )
            .unwrap()
            .run_id;
        let trigger = store.claim("w", now + 1).unwrap().unwrap();
        store.finish(&trigger, &trigger.input, now + 1).unwrap();
        let ask = store.claim("w", now + 2).unwrap().unwrap();
        assert_eq!(ask.node.id, "ask");
        store.finish(&ask, &ask.input, now + 3).unwrap();
        let tasks = store
            .list_human_tasks(&HumanTaskQuery {
                workspace_id: None,
                status: None,
                run_id: Some(run),
                limit: None,
            })
            .unwrap();
        assert_eq!(tasks.len(), 1);
        (tasks[0].title.clone(), tasks[0].instructions.clone())
    };

    save(&mut store, &asking("zoned", Some("+05:30")));
    let (title, instructions) = task(&mut store, "zoned", MONDAY);
    assert!(
        title.starts_with("At ") && title.ends_with("+05:30"),
        "{title}"
    );
    // What travels with the variables is not a variable here either.
    assert!(instructions.ends_with(" []"), "{instructions}");

    save(&mut store, &asking("plain", None));
    let (title, _) = task(&mut store, "plain", MONDAY + HOUR);
    assert!(title.ends_with('Z'), "{title}");
}

#[test]
fn a_date_step_without_a_zone_reads_the_clock_of_its_workflow() {
    use reddington::workflow_transform::{TransformBinding, apply_transform};
    use std::collections::BTreeMap;

    let step = |extra: Value| -> TransformBinding {
        let mut binding = json!({"operation": "date_format", "value_path": ["at"],
            "output_field": "local", "format": "yyyy-MM-dd HH:mm"});
        for (key, value) in extra.as_object().unwrap() {
            binding[key] = value.clone();
        }
        serde_json::from_value(binding).unwrap()
    };
    let input: Payload = serde_json::from_value(json!({"at": "2027-01-04T01:30:00Z"})).unwrap();
    let local = |binding: &TransformBinding, vars: &BTreeMap<String, String>| {
        apply_transform(binding, vars, &input).unwrap()["local"].clone()
    };
    let none = BTreeMap::new();
    let workflow_zone: BTreeMap<String, String> =
        [(VARS_KEY.to_owned(), "America/Sao_Paulo".to_owned())].into();

    assert_eq!(local(&step(json!({})), &none), json!("2027-01-04 01:30"));
    assert_eq!(
        local(&step(json!({})), &workflow_zone),
        json!("2027-01-03 22:30")
    );
    // The step's own zone wins over the workflow's.
    let tokyo = step(json!({"utc_offset": "Asia/Tokyo"}));
    assert_eq!(local(&tokyo, &workflow_zone), json!("2027-01-04 10:30"));
    assert_eq!(local(&tokyo, &none), json!("2027-01-04 10:30"));

    // A part of the date is read on that clock too.
    let hour: TransformBinding = serde_json::from_value(json!({"operation": "date_extract",
        "value_path": ["at"], "output_field": "hour", "part": "hour"}))
    .unwrap();
    assert_eq!(
        apply_transform(&hour, &workflow_zone, &input).unwrap()["hour"],
        json!(22)
    );
    assert_eq!(
        apply_transform(&hour, &none, &input).unwrap()["hour"],
        json!(1)
    );

    // An operation that reads no clock is the same with and without it.
    let upper: TransformBinding =
        serde_json::from_value(json!({"operation": "pick", "keys": ["at"]})).unwrap();
    assert_eq!(
        apply_transform(&upper, &workflow_zone, &input).unwrap(),
        apply_transform(&upper, &none, &input).unwrap()
    );
}
