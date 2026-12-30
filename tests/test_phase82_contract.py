"""Contract checks: a run that stops after one node."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase82ContractTests(unittest.TestCase):
    def test_the_request_is_an_event_of_the_run(self):
        module = read("src/workflow_stop_after.rs")
        self.assertIn('pub const EVENT: &str = "run.stop_after";', module)
        self.assertIn('pub const NOT_RUN: &str = "step.not_run";', module)
        self.assertIn("which is not a node of this workflow", module)
        self.assertIn("pub mod workflow_stop_after;", read("src/lib.rs"))
        # No migration: the SQLite version stays where the earlier phases left it.
        self.assertIn("pub const SCHEMA_VERSION: i64 = 65;", read("src/harness.rs"))

        store = read("src/sqlite.rs")
        enqueue = store[store.index("fn enqueue_run("):]
        enqueue = enqueue[:enqueue.index("\n}\n")]
        # Recorded where the run is queued, before its first step is looked at.
        seed = store[store.index("fn seed_run("):]
        seed = seed[:seed.index("\n}\n")]
        queued = seed.index('event(tx, run_id, None, "run.queued", now)?;')
        recorded = seed.index("crate::workflow_stop_after::record(tx, run_id, node, now)?;")
        self.assertLess(queued, recorded)
        self.assertNotIn("settle_run(", seed)
        self.assertLess(enqueue.index("seed_run("), enqueue.index("settle_run("))
        self.assertIn("crate::workflow_stop_after::validate(&selected.workflow, node)?;", store)
        self.assertIn("|| crate::workflow_stop_after::target(&tx, run_id)? != request.stop_after", store)

    def test_a_step_outside_the_scope_is_handed_on_not_run(self):
        engine = read("src/permission.rs")
        settle = engine[engine.index("pub(crate) fn settle_run("):]
        self.assertIn(".map(|node| crate::workflow_stop_after::scope(&workflow, &node));", settle)
        off = settle.index("crate::workflow_disabled::settle_step(")
        outside = settle.index(".is_some_and(|scope| !scope.contains(&node_id))")
        gate = settle.index("let mode = effective_mode(&workflow, node);")
        # After a deactivated node is settled and before any permission gate.
        self.assertLess(off, outside)
        disabled_call = "".join(settle[off:outside].split())
        self.assertIn("settle_step(tx,run,node,parent.as_deref(),now,workflow.item_mode,)?;", disabled_call)
        self.assertLess(outside, gate)
        self.assertIn("&& crate::workflow_disabled::can_deactivate(node.kind)", settle[outside:gate])
        self.assertIn("crate::workflow_stop_after::NOT_RUN,", settle[outside:gate])
        self.assertIn("pub(crate) fn hand_on(", read("src/workflow_disabled.rs"))

    def test_replays_stop_where_the_run_stopped(self):
        store = read("src/sqlite.rs")
        admission = store[store.index("pub(crate) fn read_replay_request("):store.index("fn replay_run(")]
        self.assertIn("let stop_after = crate::workflow_stop_after::target(connection, id)?;", admission)
        self.assertIn("Ok(StartRun {", admission)
        self.assertIn("stop_after,", admission)
        self.assertIn("Self::read_replay_request(&self.connection, id)?", store)
        self.assertIn("SqliteStore::read_replay_request(tx, run)", read("src/run_history_ops.rs"))
        dlq = read("src/studio_dlq.rs")
        self.assertIn("let stop_after = self.replayed_stop(&entry)?;", dlq)
        self.assertIn("which the workflow no longer has; run the workflow instead", dlq)
        # Every other way to start a run runs everything.
        for path in ("src/workflow_webhook.rs", "src/workflow_schedule.rs", "src/published_apps.rs",
                     "src/channel_gateways.rs", "src/workspace_routines.rs", "src/workflow_subworkflow.rs"):
            source = read(path)
            self.assertIn("stop_after: None,", source, path)
            self.assertNotIn("stop_after: Some", source, path)

    def test_the_views_say_what_was_not_run(self):
        model = read("src/model.rs")
        self.assertIn("pub stop_after: Option<String>,", model)
        self.assertIn("pub not_run: bool,", model)
        self.assertIn('"step.not_run" => "node_not_run",', read("src/run_events.rs"))
        self.assertIn('"node_not_run" => "not_run",', read("src/run_events.rs"))
        self.assertIn("not_run: step.not_run,", read("src/run_timeline.rs"))
        self.assertIn('"succeeded" if not_run.contains(&node_id) => "skipped",', read("src/workflow_resilience.rs"))

    def test_the_editor_and_the_cli_ask_for_it(self):
        editor = read("web/editor.js")
        self.assertIn("...(upTo ? { stop_after: upTo } : {})", editor)
        self.assertIn("title: 'Run Up To Selected Node'", editor)
        self.assertIn("byId('run').onclick = action(async () => {", editor)
        shell = read("web/n8n-shell.js")
        self.assertIn("byId('node-editor-execute-step')?.addEventListener('click', runSelected)", shell)
        self.assertIn("['▶', 'Run up to this node', runSelected],", shell)
        live = read("web/studio-live.js")
        self.assertIn("'node_not_run',", live)
        self.assertIn("state.live[event.node_id] !== 'not_run'", live)
        cli = read("src/run_cli.rs")
        self.assertIn("[--stop-after NODE]", cli)
        self.assertIn("stop_after: options.stop_after.clone(),", cli)

    def test_wiring(self):
        self.assertIn("python3 tests/studio_phase82_run_up_to_node_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 82)", read("CHANGELOG.md"))
        self.assertIn("## Phase 82", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of running up to a node (Phase 82)", read("docs/RELEASE_READINESS.md"))
        self.assertIn("src/workflow_stop_after.rs", read("docs/PARITY_MATRIX.md"))


if __name__ == "__main__":
    unittest.main()
