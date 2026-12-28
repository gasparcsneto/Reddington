"""Contract checks for the review fixes in the engine and its data."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase67ContractTests(unittest.TestCase):
    def test_stopping_does_not_wait_for_open_streams(self):
        main = read("src/main.rs")
        self.assertIn("const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);", main)
        stop = main[main.index("_ = stopped => {"):main.index("collector.abort();")]
        # Work stops being taken before the bounded wait starts.
        self.assertLess(stop.index("worker.abort();"), stop.index("tokio::time::timeout(SHUTDOWN_GRACE"))

    def test_scripts_run_with_the_store_free(self):
        main = read("src/main.rs")
        for prepare, settle in (("prepare_code_claim", "settle_code_claim"), ("prepare_loop_claim", "settle_loop_claim")):
            block = main[main.index(f"s.{prepare}(&claim)"):main.index(f"s.{settle}(&claim, outcome, now_ms())")]
            self.assertIn("tokio::task::spawn_blocking(move || job.run(&input))", block, prepare)
        # Outside a pinned step, the worker never runs a script inside a store call.
        self.assertEqual(main.count("s.execute_code_claim("), 1)
        self.assertNotIn("s.execute_loop_claim(", main)

    def test_loop_templates_are_rendered_in_one_pass(self):
        loop = read("src/workflow_loop.rs")
        self.assertNotIn("fn replace_payload_tokens", loop)
        self.assertIn("interpolate_with(template, vars, input, |raw| {", loop)
        self.assertIn("pub fn interpolate_with(", read("src/workspace_vars.rs"))

    def test_payload_files_are_read_from_the_runs_workspace(self):
        media = read("src/workflow_media.rs")
        # Phase 159: a step whose workspace cannot be read is handed no file,
        # where it used to be handed the files of every workspace.
        self.assertIn("match store.step_workspace() {", media)
        self.assertIn("Some(Ok(workspace)) => multimodal_scoped(store, input, Some(Some(&workspace))),", media)
        self.assertIn("pub fn step_workspace(&self) -> Option<crate::model::Result<String>>", read("src/run_limits.rs"))

    def test_tables_count_and_delete_every_match(self):
        tables = read("src/workspace_tables.rs")
        self.assertEqual(tables.count("self.rows_matching(table_id, query, MAX_ROWS as usize)?"), 2)
        node = read("src/workflow_data_table.rs")
        self.assertIn("data_table delete needs a filter value", node)
        self.assertIn(".take(DELETED_ROWS_LISTED)", node)

    def test_public_hosts_cover_inbound_routes_only(self):
        main = read("src/main.rs")
        inbound = main[main.index("fn inbound_path(path: &str) -> bool {"):main.index("fn public_origin(")]
        for route in ("/api/webhooks/", "/hooks/routines/", "/api/run/", "/app/", "/v1/chat/completions",
                      "/api/integrations/oauth/callback"):
            self.assertIn(f'"{route}"', inbound)
        for route in ("/api/workflows", "/api/session", "/api/files", "/api/runs"):
            self.assertNotIn(f'"{route}', inbound)
        guard = main[main.index("async fn local_guard("):]
        guard = guard[:guard.index("\n}\n")]
        self.assertIn("let trusted =\n        trusted_origin(request.headers()) || public_origin(request.headers(), request.uri().path());", guard)
        # What is not trusted is refused, but for a webhook call from a page elsewhere,
        # which goes on marked for the webhook's own handler to admit or refuse.
        self.assertIn("if !trusted && foreign_webhook_call(request.headers(), request.uri().path()) {\n        request.extensions_mut().insert(ForeignOrigin);\n    } else if !trusted {", guard)
        foreign = main[main.index("fn foreign_webhook_call("):main.index("async fn local_guard(")]
        self.assertIn('if !trigger_webhook_path(path) || !headers.contains_key("origin") {\n        return false;', foreign)
        self.assertIn("trusted_origin(&bare) || public_origin(&bare, path)", foreign)
        # Declared once and set once, here in the guard.
        self.assertEqual(main.count("struct ForeignOrigin;"), 1)
        self.assertEqual(main.count("insert(ForeignOrigin)"), 1)
        self.assertIn("REDDINGTON_PUBLIC_HOSTS", read("README.md"))

    def test_ci_runs_what_exists(self):
        workflow = read(".github/workflows/phase-0.yml")
        for smoke in ("studio_phase67_engine_data_smoke", "model_provider_api_smoke", "session_api_smoke",
                      "workspace_api_smoke", "studio_phase6_api_smoke", "studio_phase8_api_smoke",
                      "studio_phase9_api_smoke", "studio_phase18_api_smoke", "studio_phase19_api_smoke",
                      "studio_phase20_api_smoke", "studio_phase21_api_smoke", "studio_phase22_api_smoke"):
            self.assertIn(f"python3 tests/{smoke}.py", workflow)
        # Every web module is syntax-checked.
        for module in sorted((ROOT / "web").glob("*.js")):
            self.assertIn(f"web/{module.name}", workflow, module.name)
        self.assertIn("(Phase 67)", read("CHANGELOG.md"))
        self.assertIn("## Phase 67", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))


if __name__ == "__main__":
    unittest.main()
