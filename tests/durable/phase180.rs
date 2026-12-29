//! A count of runs that keep their content, set by a workflow for its own
//! runs: apart for runs that succeeded and runs that did not, judged by the
//! revision the run ran with, beside the minutes of Phase 108.
use super::Database;
use super::phase50::files_contain;
use super::phase108::{cancelled, entries_of_the_passes, expired, off, pass, publish, succeeded};
use reddington::history_retention::Policy;
use reddington::ports::{ExecutionQueue, WorkflowStore};
use serde_json::json;

const MINUTE: i64 = 60_000;
const DAY: i64 = 86_400_000;
const NOW: i64 = 1_800_000_000_000;

/// The newest runs of the workflow that succeeded keep what they carried,
/// as many as it asks; the ones before them lose it. Its other runs and
/// every other workflow's runs are left as they are.
#[test]
fn a_workflow_keeps_the_content_of_its_last_runs_that_succeeded() {
    let path = Database::new();
    let mut store = path.open();
    publish(&mut store, "counted", Some(json!({"success_count": 2})));
    publish(&mut store, "plain", None);
    let first = succeeded(&mut store, "counted", "FIRST-SUCCESS", NOW - 50 * MINUTE);
    let second = succeeded(&mut store, "counted", "SECOND-SUCCESS", NOW - 40 * MINUTE);
    let third = succeeded(&mut store, "counted", "THIRD-SUCCESS", NOW - 30 * MINUTE);
    let fourth = succeeded(&mut store, "counted", "FOURTH-SUCCESS", NOW - 20 * MINUTE);
    let fifth = succeeded(&mut store, "counted", "FIFTH-SUCCESS", NOW - 10 * MINUTE);
    let failed = cancelled(&mut store, "counted", "OLD-FAILURE", NOW - 40 * DAY);
    let other = succeeded(&mut store, "plain", "OTHER-WORKFLOW", NOW - 40 * DAY);
    let runs = [first, second, third, fourth, fifth, failed, other];

    assert_eq!(pass(&mut store, NOW), 3);
    assert_eq!(
        expired(&store, &runs),
        [true, true, true, false, false, false, false]
    );
    let view = ExecutionQueue::run(&store, first).unwrap();
    assert_eq!(view.state, "succeeded");
    assert_eq!(view.steps.len(), 2);
    assert!(view.input.is_empty());
    assert!(view.steps.iter().all(|step| step.output.is_none()));
    for gone in ["FIRST-SUCCESS", "SECOND-SUCCESS", "THIRD-SUCCESS"] {
        assert!(!files_contain(&path, gone), "{gone} is still stored");
    }
    for kept in [
        "FOURTH-SUCCESS",
        "FIFTH-SUCCESS",
        "OLD-FAILURE",
        "OTHER-WORKFLOW",
    ] {
        assert!(files_contain(&path, kept), "{kept} was removed");
    }
    let refused = store.replay(first, NOW).unwrap_err().to_string();
    assert!(refused.contains("past its keep time"), "{refused}");
    // A kept one can still be replayed; the replay is a run of the workflow
    // too, so it is asked for after the look below.
    let entries = entries_of_the_passes(&path);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["removed"], json!({"runs": 3}));
    assert_eq!(entries[0]["runs_by_workflow_setting"], json!(3));

    // Nothing is taken twice, at any later time: a count does not age.
    assert_eq!(pass(&mut store, NOW), 0);
    assert_eq!(pass(&mut store, NOW + 400 * DAY), 0);
    assert_eq!(entries_of_the_passes(&path).len(), 1);

    // Each run that succeeds after that pushes the oldest kept one out, one
    // by one, pass after pass.
    let mut kept = vec![fourth, fifth];
    for round in 0..6 {
        let at = NOW + (round + 1) * MINUTE;
        let newest = succeeded(&mut store, "counted", &format!("LATER-{round}"), at);
        kept.push(newest);
        assert_eq!(pass(&mut store, at + 2), 1, "round {round}");
        let out = kept.remove(0);
        assert_eq!(expired(&store, &[out]), [true], "round {round}");
        assert_eq!(expired(&store, &kept), [false, false], "round {round}");
        assert_eq!(pass(&mut store, at + 3), 0, "round {round}");
    }
    // A failure does not push a success out, and another workflow's run pushes nothing.
    cancelled(&mut store, "counted", "LATE-FAILURE", NOW + 10 * MINUTE);
    succeeded(&mut store, "plain", "LATE-OTHER", NOW + 10 * MINUTE);
    assert_eq!(pass(&mut store, NOW + 11 * MINUTE), 0);
    assert_eq!(expired(&store, &kept), [false, false]);
    assert_eq!(expired(&store, &[failed, other]), [false, false]);
    // A kept run can be replayed, and the replay counts as a run of the workflow.
    let again = store.replay(kept[1], NOW + 12 * MINUTE).unwrap().run_id;
    while reddington::worker::tick(
        &mut store,
        &reddington::worker::PureExecutor,
        "worker",
        || NOW + 12 * MINUTE + 1,
    )
    .unwrap()
    {}
    assert_eq!(
        ExecutionQueue::run(&store, again).unwrap().state,
        "succeeded"
    );
    assert_eq!(pass(&mut store, NOW + 13 * MINUTE), 1);
    assert_eq!(
        expired(&store, &[kept[0], kept[1], again]),
        [true, false, false]
    );
}

/// Runs that succeeded and runs that did not are counted apart, each
/// against its own number, and either can be left without one.
#[test]
fn runs_that_did_not_succeed_are_counted_apart() {
    let path = Database::new();
    let mut store = path.open();
    publish(
        &mut store,
        "split",
        Some(json!({"success_count": 3, "failure_count": 1})),
    );
    publish(&mut store, "errors", Some(json!({"failure_count": 2})));
    let ok_one = succeeded(&mut store, "split", "OK-ONE", NOW - 9 * MINUTE);
    let bad_one = cancelled(&mut store, "split", "BAD-ONE", NOW - 8 * MINUTE);
    let ok_two = succeeded(&mut store, "split", "OK-TWO", NOW - 7 * MINUTE);
    let bad_two = cancelled(&mut store, "split", "BAD-TWO", NOW - 6 * MINUTE);
    let bad_three = cancelled(&mut store, "split", "BAD-THREE", NOW - 5 * MINUTE);
    // Five successes and two failures of the other workflow: none over its count of failures.
    let mut others = Vec::new();
    for round in 0..5 {
        others.push(succeeded(
            &mut store,
            "errors",
            &format!("E-OK-{round}"),
            NOW - (20 - round) * MINUTE,
        ));
    }
    others.push(cancelled(&mut store, "errors", "E-BAD-1", NOW - 4 * MINUTE));
    others.push(cancelled(&mut store, "errors", "E-BAD-2", NOW - 3 * MINUTE));

    assert_eq!(pass(&mut store, NOW), 2);
    assert_eq!(
        expired(&store, &[ok_one, bad_one, ok_two, bad_two, bad_three]),
        [false, true, false, true, false]
    );
    assert_eq!(expired(&store, &others), [false; 7]);
    // Two more successes: the first is the fourth from the end now.
    succeeded(&mut store, "split", "OK-THREE", NOW + MINUTE);
    assert_eq!(pass(&mut store, NOW + 2 * MINUTE), 0);
    succeeded(&mut store, "split", "OK-FOUR", NOW + 3 * MINUTE);
    assert_eq!(pass(&mut store, NOW + 4 * MINUTE), 1);
    assert_eq!(expired(&store, &[ok_one, ok_two]), [true, false]);
    // A third failure of the other workflow takes its first.
    cancelled(&mut store, "errors", "E-BAD-3", NOW + 5 * MINUTE);
    assert_eq!(pass(&mut store, NOW + 6 * MINUTE), 1);
    assert_eq!(
        expired(&store, &others),
        [false, false, false, false, false, true, false]
    );
}

/// A run is held to the count of the revision it ran with. Every run of
/// the workflow that ended the same way after it counts, whatever revision
/// that one ran with; a run of a revision with no count is never taken.
#[test]
fn a_run_is_judged_by_the_count_of_its_revision() {
    let path = Database::new();
    let mut store = path.open();
    publish(&mut store, "flow", None);
    let before = succeeded(&mut store, "flow", "BEFORE-THE-COUNT", NOW - 9 * DAY);
    assert_eq!(pass(&mut store, NOW - 8 * DAY), 0);

    publish(&mut store, "flow", Some(json!({"success_count": 1})));
    let one_a = succeeded(&mut store, "flow", "ONE-A", NOW - 7 * DAY);
    // Saving the count does not reach back: the run before it keeps its content.
    assert_eq!(pass(&mut store, NOW - 7 * DAY + MINUTE), 0);
    let one_b = succeeded(&mut store, "flow", "ONE-B", NOW - 6 * DAY);
    assert_eq!(pass(&mut store, NOW - 6 * DAY + MINUTE), 1);
    assert_eq!(
        expired(&store, &[before, one_a, one_b]),
        [false, true, false]
    );

    // Three for the next revision: its runs wait for three after them,
    // and they count against the run of the revision with one.
    publish(&mut store, "flow", Some(json!({"success_count": 3})));
    let three_a = succeeded(&mut store, "flow", "THREE-A", NOW - 5 * DAY);
    assert_eq!(pass(&mut store, NOW - 5 * DAY + MINUTE), 1);
    assert_eq!(expired(&store, &[one_b, three_a]), [true, false]);

    // The count taken away: the runs that had it are still held to it.
    publish(&mut store, "flow", None);
    let none_a = succeeded(&mut store, "flow", "NONE-A", NOW - 4 * DAY);
    let none_b = succeeded(&mut store, "flow", "NONE-B", NOW - 3 * DAY);
    assert_eq!(pass(&mut store, NOW - 3 * DAY + MINUTE), 0);
    let none_c = succeeded(&mut store, "flow", "NONE-C", NOW - 2 * DAY);
    assert_eq!(pass(&mut store, NOW - 2 * DAY + MINUTE), 1);
    assert_eq!(
        expired(&store, &[before, three_a, none_a, none_b, none_c]),
        [false, true, false, false, false]
    );
    // A new process reads the same from the revisions.
    drop(store);
    let mut store = path.open();
    assert_eq!(pass(&mut store, NOW), 0);
    publish(&mut store, "flow", Some(json!({"success_count": 1})));
    let last = succeeded(&mut store, "flow", "LAST", NOW + MINUTE);
    succeeded(&mut store, "flow", "AFTER-LAST", NOW + 2 * MINUTE);
    assert_eq!(pass(&mut store, NOW + 3 * MINUTE), 1);
    assert_eq!(
        expired(&store, &[before, none_a, none_b, none_c, last]),
        [false, false, false, false, true]
    );
}

/// With minutes and a count on the same runs, the content goes at
/// whichever is reached first.
#[test]
fn minutes_and_a_count_go_by_whichever_is_first() {
    let path = Database::new();
    let mut store = path.open();
    publish(
        &mut store,
        "both",
        Some(json!({"success_minutes": 60, "success_count": 2})),
    );
    let old = succeeded(&mut store, "both", "OLD", NOW - 90 * MINUTE);
    let middle = succeeded(&mut store, "both", "MIDDLE", NOW - 30 * MINUTE);
    let recent = succeeded(&mut store, "both", "RECENT", NOW - 10 * MINUTE);
    // The oldest is past both.
    assert_eq!(pass(&mut store, NOW), 1);
    assert_eq!(
        expired(&store, &[old, middle, recent]),
        [true, false, false]
    );
    // A run more: the middle one is over the count, half an hour before its minutes.
    let newest = succeeded(&mut store, "both", "NEWEST", NOW + MINUTE);
    assert_eq!(pass(&mut store, NOW + 2 * MINUTE), 1);
    assert_eq!(
        expired(&store, &[middle, recent, newest]),
        [true, false, false]
    );
    // The other two are within the count, and go at their hour.
    assert_eq!(pass(&mut store, NOW + 49 * MINUTE), 0);
    assert_eq!(pass(&mut store, NOW + 51 * MINUTE), 1);
    assert_eq!(expired(&store, &[recent, newest]), [true, false]);
    assert_eq!(pass(&mut store, NOW + 62 * MINUTE), 1);
    assert_eq!(expired(&store, &[newest]), [true]);
    // A run that lost its content still counts: one more does not need two to push it out.
    let after = succeeded(&mut store, "both", "AFTER", NOW + 70 * MINUTE);
    let last = succeeded(&mut store, "both", "LAST", NOW + 71 * MINUTE);
    assert_eq!(pass(&mut store, NOW + 72 * MINUTE), 0);
    let beyond = succeeded(&mut store, "both", "BEYOND", NOW + 73 * MINUTE);
    assert_eq!(pass(&mut store, NOW + 74 * MINUTE), 1);
    assert_eq!(
        expired(&store, &[after, last, beyond]),
        [true, false, false]
    );
}

/// The bounds of the instance hold beside the workflow's count: a run goes
/// at the first it passes, once.
#[test]
fn with_the_bounds_of_the_instance_a_run_goes_at_whichever_comes_first() {
    let path = Database::new();
    let mut store = path.open();
    publish(&mut store, "counted", Some(json!({"success_count": 2})));
    publish(&mut store, "plain", None);
    let a = succeeded(&mut store, "counted", "A", NOW - 3 * DAY);
    let b = succeeded(&mut store, "counted", "B", NOW - 2 * DAY);
    let c = succeeded(&mut store, "counted", "C", NOW - DAY);
    let plain = succeeded(&mut store, "plain", "PLAIN", NOW - 2 * DAY);
    // The instance keeps a day and a half: `a` is past both, `b` and `plain` past the instance's.
    let policy = Policy {
        run_ms: Some(36 * 60 * MINUTE),
        ..off()
    };
    let purged = store.purge_history(NOW, &policy, 2_000).unwrap();
    assert_eq!(purged.total(), 3);
    assert_eq!(
        expired(&store, &[a, b, c, plain]),
        [true, true, false, true]
    );
    let entries = entries_of_the_passes(&path);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["removed"], json!({"runs": 3}));
    assert_eq!(store.purge_history(NOW, &policy, 2_000).unwrap().total(), 0);
    // The instance asks for the last five runs: the workflow's two is less.
    let count = Policy {
        run_count: Some(5),
        ..off()
    };
    let d = succeeded(&mut store, "counted", "D", NOW + MINUTE);
    assert_eq!(
        store
            .purge_history(NOW + 2 * MINUTE, &count, 2_000)
            .unwrap()
            .total(),
        0
    );
    let e = succeeded(&mut store, "counted", "E", NOW + 3 * MINUTE);
    assert_eq!(
        store
            .purge_history(NOW + 4 * MINUTE, &count, 2_000)
            .unwrap()
            .total(),
        1
    );
    assert_eq!(expired(&store, &[c, d, e]), [true, false, false]);
}

/// Runs that ended in the same millisecond as the oldest kept one are kept
/// with it, as the count of the instance does.
#[test]
fn runs_that_ended_together_with_the_oldest_kept_one_are_kept_with_it() {
    let path = Database::new();
    let mut store = path.open();
    publish(&mut store, "ties", Some(json!({"failure_count": 1})));
    let early = cancelled(&mut store, "ties", "EARLY", NOW - 5 * MINUTE);
    let twin_a = cancelled(&mut store, "ties", "TWIN-A", NOW - MINUTE);
    let twin_b = cancelled(&mut store, "ties", "TWIN-B", NOW - MINUTE);
    assert_eq!(pass(&mut store, NOW), 1);
    assert_eq!(
        expired(&store, &[early, twin_a, twin_b]),
        [true, false, false]
    );
    let later = cancelled(&mut store, "ties", "LATER", NOW + MINUTE);
    assert_eq!(pass(&mut store, NOW + 2 * MINUTE), 2);
    assert_eq!(
        expired(&store, &[twin_a, twin_b, later]),
        [true, true, false]
    );
}

/// A pass takes the oldest runs first and no more than its batch; the rest
/// go in the passes after it. A workflow with fewer runs than its count
/// has nothing taken.
#[test]
fn a_pass_takes_no_more_than_its_batch_and_nothing_under_the_count() {
    let path = Database::new();
    let mut store = path.open();
    publish(&mut store, "many", Some(json!({"success_count": 1})));
    publish(&mut store, "few", Some(json!({"success_count": 100000})));
    let mut runs = Vec::new();
    for round in 0..8 {
        runs.push(succeeded(
            &mut store,
            "many",
            &format!("MANY-{round}"),
            NOW - (60 - round) * MINUTE,
        ));
        succeeded(
            &mut store,
            "few",
            &format!("FEW-{round}"),
            NOW - (60 - round) * MINUTE,
        );
    }
    for (pass_number, gone) in [(1, 3), (2, 6), (3, 7), (4, 7)] {
        store.purge_history(NOW, &off(), 3).unwrap();
        let taken: Vec<bool> = expired(&store, &runs);
        assert_eq!(
            taken.iter().filter(|taken| **taken).count(),
            gone,
            "pass {pass_number}"
        );
        // The oldest first.
        assert!(
            taken[..gone].iter().all(|taken| *taken),
            "pass {pass_number}"
        );
    }
    for round in 0..8 {
        assert!(files_contain(&path, &format!("FEW-{round}")));
    }
}

/// The count is checked when the workflow is saved, and travels with the document.
#[test]
fn a_count_is_checked_at_the_save_and_travels_with_the_document() {
    let path = Database::new();
    let mut store = path.open();
    for (bad, message) in [
        (
            json!({"success_count": 0}),
            "run_keep.success_count must be from 1 to 100000",
        ),
        (
            json!({"failure_count": 100001}),
            "run_keep.failure_count must be from 1 to 100000",
        ),
    ] {
        let mut workflow = json!({"schema_version": 1, "id": "refused", "name": "refused",
            "nodes": [{"id": "start", "kind": "manual"}], "edges": []});
        workflow["run_keep"] = bad;
        let workflow: reddington::model::Workflow = serde_json::from_value(workflow).unwrap();
        let refused = store
            .publish(reddington::model::Publication {
                workflow,
                expected_revision: None,
                version_note: None,
            })
            .unwrap_err();
        assert_eq!(
            refused.to_string(),
            reddington::model::Error::Invalid(message.into()).to_string()
        );
    }
    assert!(reddington::ports::WorkflowStore::revision(&store, "refused", None).is_err());
    publish(
        &mut store,
        "kept",
        Some(json!({"failure_count": 7, "success_minutes": 5})),
    );
    let read = reddington::ports::WorkflowStore::revision(&store, "kept", None).unwrap();
    assert_eq!(
        serde_json::to_value(&read.workflow).unwrap()["run_keep"],
        json!({"success_minutes": 5, "failure_count": 7})
    );
}
