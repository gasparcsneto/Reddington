"""Contract checks: answers that were made up are the real ones, or an honest "no"."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase68ContractTests(unittest.TestCase):
    def test_a_published_run_answers_with_the_reply_never_the_prompt(self):
        apps = read("src/published_apps.rs")
        picker = apps[apps.index("fn preferred_text(output: &Payload) -> Option<String> {"):apps.index("pub fn run_output_value(")]
        self.assertLess(picker.index('"reply",'), picker.index('"transformed",'))
        self.assertNotIn('"prompt",', picker)

    def test_usage_is_the_runs_record(self):
        apps = read("src/published_apps.rs")
        self.assertIn('"usage": openai_usage(spent),', apps)
        self.assertNotIn('"prompt_tokens": 0,', apps)
        self.assertIn("store.run_limits_view(run_id)", read("src/published_apps_api.rs"))

    def test_stream_requests_get_a_stream(self):
        api = read("src/published_apps_api.rs")
        handler = api[api.index("async fn chat_completions("):api.index("async fn list_models(")]
        # Admission is refused as JSON before any stream starts.
        self.assertLess(handler.index("admit_openai("), handler.index("if request.stream == Some(true) {"))
        stream = api[api.index("fn completion_stream("):api.index("async fn run_published(")]
        # Since Phase 151 the frames of each form are made by `Wire`: the chat form ends with
        # the marker, and a run that gave no answer is an error frame with its reason.
        wire = api[api.index("impl Wire {"):api.index("fn completion_stream(")]
        self.assertIn('data: "[DONE]".into(),', wire)
        self.assertIn("if let Some(frame) = wire.end() {", stream)
        self.assertIn("let (code, message) = run_failure(&run);", stream)
        self.assertIn("vec![wire.failure(code, &message)]", stream)
        self.assertIn('"chat.completion.chunk"', read("src/published_apps.rs"))

    def test_a_connector_is_healthy_only_if_its_server_answered(self):
        store = read("src/mcp_connectors.rs")
        self.assertIn("pub fn contactable(connector: &McpConnector) -> bool {", store)
        self.assertIn('issues.push(format!("the server did not answer: {reason}"));', store)
        self.assertIn("status = HealthStatus::Unknown;", store)
        api = read("src/mcp_connectors_api.rs")
        self.assertIn("Some(reach(&connector).await)", api)
        self.assertIn("store.check_mcp_connector(&id, reached, now_ms())", api)
        self.assertIn("the server answered with", read("web/editor.js"))

    def test_parallel_loops_run_in_parallel(self):
        main = read("src/main.rs")
        self.assertIn("const LOOP_PARALLEL: usize = 4;", main)
        self.assertIn("reddington::workflow_loop::LoopMode::Parallel => LOOP_PARALLEL,", main)
        self.assertIn("futures_util::stream::iter(jobs).buffered(width)", main)

    def test_the_self_check_checks(self):
        system = read("src/studio_system.rs")
        self.assertNotIn("CREATE TEMP TABLE", system)
        self.assertNotIn("kinds.len() != 28", system)
        self.assertIn("serde_json::from_value::<crate::model::NodeKind>", system)
        self.assertIn('timed("helper_scripts", validate_helpers)', system)
        # Missing helpers still make health degraded; since Phase 72 they are named as the reason.
        self.assertIn("let missing = missing_helpers();\n    if !missing.is_empty() {", system)
        self.assertIn('"helper scripts are missing: {}"', system)

    def test_a_create_call_with_no_clear_answer_is_not_a_refusal(self):
        rental = read("src/compute_rental.rs")
        create = rental[rental.index("pub async fn create("):rental.index("/// Reads the instance's state.")]
        self.assertIn("the provider may have created an instance all the same", create)
        self.assertIn("CreateFailure::Unconfirmed", create)
        self.assertIn(".map_err(|_| unknown(", create)
        self.assertIn("if matches!(status, 400 | 401 | 402 | 403 | 404 | 405 | 422)", create)
        self.assertIn("if !(200..300).contains(&status)", create)
        self.assertIn("without a usable instance id", create)
        self.assertIn("SET status='unconfirmed'", rental)
        self.assertIn("status IN ('creating','running','destroying','unconfirmed')", rental)

    def test_wiring(self):
        self.assertIn("python3 tests/studio_phase68_real_answers_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 68)", read("CHANGELOG.md"))
        self.assertIn("## Phase 68", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))


if __name__ == "__main__":
    unittest.main()
