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
fn a_steps_clock_follows_the_newest_revision_of_its_workflow() {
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

    // The newest revision decides, as the workspace's variables do.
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
