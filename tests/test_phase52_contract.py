"""Contract checks for run ceilings and the release gate."""
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


def source(name):
    return (ROOT / "src" / name).read_text()


class Phase52ContractTests(unittest.TestCase):
    def test_every_model_call_is_metered_before_it_is_sent(self):
        model = source("workflow_model.rs")
        for entry, inner in (("pub async fn dispatch(", "dispatch_unmetered(request)"),
                             ("pub async fn dispatch_stream(", "stream_unmetered(request")):
            body = model[model.index(entry):]
            body = body[:body.index("\n}\n")]
            order = [body.index(mark) for mark in ("run_limits::admit(", inner, "run_limits::charge(")]
            self.assertEqual(order, sorted(order), entry)
            self.assertIn("map_err(Failure::LimitExceeded)?", body)
        # The unmetered bodies are private: nothing can call a model around the meter.
        self.assertIn("\nasync fn dispatch_unmetered(", model)
        self.assertIn("\nasync fn stream_unmetered(", model)
        # A live step streams through the unmetered body, so its call is counted once.
        live = model[model.index("async fn dispatch_unmetered("):model.index("pub enum StreamEnd")]
        self.assertIn("stream_unmetered(request", live)
        self.assertNotIn("dispatch_stream(", live)

    def test_a_ceiling_stops_the_run_at_the_queue(self):
        store = source("sqlite.rs")
        claim = store[store.index("    fn claim(&mut self"):store.index("    fn heartbeat(")]
        # The check comes before the step is leased.
        self.assertLess(claim.index("run_limits::stops_claim("), claim.index("UPDATE steps SET state='leased'"))
        self.assertIn("if limits.is_empty()", claim)
        entry = store[store.index("    fn finish_with_clock("):store.index("    fn fail(")]
        self.assertIn("self.finish_claim(claim, output, clock, None)", entry)
        finish = store[store.index("    pub(crate) fn finish_claim("):store.index("    pub fn fail_with_reason(")]
        # `fail` and `fail_with_reason` both settle a step in `fail_as`.
        fail = store[store.index("    fn fail_as("):]
        fail = fail[:fail.index("\n    }\n")]
        for body in (finish, fail):
            # Spend is stored after the lease check, in the transaction that settles the step.
            order = [body.index(mark) for mark in ("valid_lease(&tx, claim, now)?", "run_limits::record(&tx", "stop_at_limit(")]
            self.assertEqual(order, sorted(order))
        # A ceiling is decided before any retry or on-error handling.
        self.assertLess(fail.index("stop_at_limit("), fail.index("should_retry("))
        stop = store[store.index("fn stop_at_limit("):]
        stop = stop[:stop.index("\n}\n")]
        self.assertIn("terminal_failure(tx, run, node, kind.code(), now)?", stop)

    def test_ceilings_are_off_by_default_and_documented(self):
        guard = source("ops_guard.rs")
        defaults = guard[guard.index("impl Default for Limits"):guard.index("pub const VARIABLES")]
        for field in ("run_max_tokens", "run_max_cost_cents", "run_max_steps"):
            self.assertRegex(defaults, rf"{field}: None")
        env = (ROOT / ".env.example").read_text()
        doc = (ROOT / "docs" / "OPERATIONAL_PROTECTION.md").read_text()
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        for variable in ("REDDINGTON_RUN_MAX_TOKENS", "REDDINGTON_RUN_MAX_COST_CENTS", "REDDINGTON_RUN_MAX_STEPS"):
            lines = [line for line in env.splitlines() if variable in line]
            self.assertTrue(lines and all(line.startswith("# ") for line in lines), variable)
            self.assertIn(f"`{variable}`", doc)
            self.assertIn(f"`{variable}`", guide)
        self.assertIn("## 9. Run ceilings and the release gate (Phase 52)", doc)
        self.assertIn("## Phase 52 run ceilings and the release gate", guide)
        self.assertIn("### Run ceilings and the release gate (Phase 52)", (ROOT / "CHANGELOG.md").read_text())
        model = source("model.rs")
        self.assertIn("pub limits: Option<crate::run_limits::RunLimits>", model)
        self.assertRegex(model, r'skip_serializing_if = "Option::is_none"\)\]\s*pub limits:')

    def test_a_gated_app_never_runs_an_untested_revision(self):
        apps = source("published_apps.rs")
        # Since Phase 163 the second entry is the keyed submit, which the older name hands on to.
        for entry in ("pub fn submit_published_run(", "pub fn submit_published_request("):
            body = apps[apps.index(entry):]
            body = body[:body.index("\n    }\n")]
            self.assertLess(body.index("self.published_revision(app)?"), body.index("self.submit("))
            self.assertNotIn("revision: None", body)
        handed = apps[apps.index("pub fn submit_published_run_from("):]
        self.assertIn("self.submit_published_request(app, input, now, source, None)", handed[:handed.index("\n    }\n")])
        # The one case in which the gate is not asked: the request names a run that already exists, and gets that run.
        keyed = apps[apps.index("pub fn submit_published_request("):apps.index("pub const IDEMPOTENCY_HEADER")]
        self.assertRegex(
            keyed,
            r"let revision = match earlier \{\s+Some\(revision\) => Some\(revision\),\s+"
            r"None => \{\s+crate::published_forms::validate_input\(&app\.mode, &app\.input_schema, &input\)\?;\s+"
            r"self\.published_revision\(app\)\?\s+\}\s+\};",
        )
        gate = source("release_gate.rs")
        tested = gate[gate.index("fn tested_revision("):gate.index("pub(crate) fn status(")]
        for condition in ("revision IS NOT NULL", "failed=0", "total>0", "created_at>=?3"):
            self.assertIn(condition, tested)
        self.assertIn("result.passed", tested)
        runner = source("workflow_tests_api.rs")
        self.assertIn("revision: Some(revision)", runner)
        self.assertNotIn("revision: None", runner)
        # The gate's test runs are exempt from the trace keep time.
        retention = source("history_retention.rs")
        rule = retention[retention.index('table: "workflow_test_runs"'):]
        self.assertIn("app.require_tests=1", rule[:rule.index("}")])

    def test_studio_and_ci(self):
        index = (ROOT / "web" / "index.html").read_text()
        for control in ("run-limit-tokens", "run-limit-cost", "run-limit-steps",
                        "publish-require-tests", "publish-gate-status"):
            self.assertIn(f'id="{control}"', index)
        # The ceilings sit with the other workflow settings, not in the header.
        self.assertLess(index.index('id="error-workflow-id"'), index.index('id="run-limit-tokens"'))
        self.assertLess(index.index('id="run-limit-steps"'), index.index('id="version-note"'))
        editor = (ROOT / "web" / "editor.js").read_text()
        for use in ("import { runLimits } from './run-limits.js'", "limits?.fill()", "limits?.store()",
                    "limits?.renderRun(run, pill)"):
            self.assertIn(use, editor)
        self.assertIn('"/run-limits.js"', source("main.rs"))
        publish = (ROOT / "web" / "published-apps.js").read_text()
        self.assertIn("require_tests: Boolean(document.getElementById('publish-require-tests')?.checked)", publish)
        self.assertIn("/release-gate", publish)
        workflow = (ROOT / ".github" / "workflows" / "phase-0.yml").read_text()
        self.assertIn("python3 tests/studio_phase52_run_ceilings_smoke.py", workflow)
        self.assertIn("node --input-type=module --check < web/run-limits.js", workflow)

    def test_an_untouched_workflow_gets_no_new_revision(self):
        # A run from the editor saves first. With the release gate, a revision
        # nobody edited would hold callers on the older, tested one.
        dlq = (ROOT / "web" / "dlq-studio.js").read_text()
        store = dlq[dlq.index("function storeErrorWorkflow()"):]
        store = store[:store.index("\n  }\n")]
        self.assertLess(store.index("if (value === (workflow.error_workflow_id ?? '')) return"), store.index("markDirty?.()"))
        limits = (ROOT / "web" / "run-limits.js").read_text()
        store = limits[limits.index("function store()"):]
        store = store[:store.index("\n  }\n")]
        limits_store = store[store.index("const before = JSON.stringify(workflow.limits ?? {})"):]
        self.assertLess(limits_store.index("=== before) return"), limits_store.index("markDirty?.()"))
        report_store = store[store.index("if (report && JSON.stringify(report) !== JSON.stringify(workflow.run_reporting ?? {})) {"):]
        self.assertLess(report_store.index("workflow.run_reporting = report"), report_store.index("markDirty?.()"))
        editor = (ROOT / "web" / "editor.js").read_text()
        save = editor[editor.index("async function save()"):]
        save = save[:save.index("\n}\n")]
        # The document that would be sent decides, compared before anything is sent.
        self.assertLess(save.index("documentText(state.doc) === state.saved"), save.index("request(scoped('/api/workflows')"))
        # What was sent is what counts as saved, not what the document became meanwhile.
        self.assertIn("const sent = documentText(state.doc)", save)
        self.assertIn("state.saved = sent", save)
        self.assertIn("state.saved = revision ? documentText(doc) : null", editor)
        audit = (ROOT / "tests" / "e2e" / "release_audit.cjs").read_text()
        self.assertIn("executing an untouched workflow left it at revision", audit)


if __name__ == "__main__":
    unittest.main()
