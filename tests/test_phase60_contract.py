"""Contract checks for stopping a run with an error and answering a webhook."""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def body_of(source, signature):
    start = source.index(signature)
    return source[start:source.index("\n}\n", start)]


class Phase60ContractTests(unittest.TestCase):
    def test_the_operations_and_the_response_mode_need_schema_29(self):
        transform = read("src/workflow_transform.rs")
        self.assertIn("pub const FLOW_VERSION: u32 = 29;", transform)
        self.assertIn("Self::StopError | Self::Respond => FLOW_VERSION,", transform)
        for operation in ("stop_error", "respond"):
            self.assertIn(f'=> "{operation}",', transform)
        model = read("src/model.rs")
        newest = re.search(r"pub const MAX_SCHEMA: u32 = (\d+);", model)
        self.assertGreaterEqual(int(newest.group(1)), 29)
        self.assertIn("trigger response_mode requires workflow schema_version {}", model)
        nodes = read("src/workflow_nodes.rs")
        self.assertIn("pub response_mode: Option<crate::webhook_response::ResponseMode>,", nodes)
        self.assertIn("response_mode belongs to webhook triggers", nodes)

    def test_a_stop_is_a_failure_that_is_never_retried_and_keeps_its_reason(self):
        ports = read("src/ports.rs")
        self.assertIn("Stopped,", ports)
        self.assertIn('Self::Stopped => "stopped",', ports)
        # Only a transient failure is retryable by itself. Since Phase 172 that has two
        # forms: one that names no wait, and one a provider asked a wait for.
        self.assertIn("matches!(self, Self::Transient | Self::Throttled(_))", body_of(ports, "pub fn retryable(self)"))
        store = read("src/sqlite.rs")
        failing = body_of(store, "fn fail_as(")
        self.assertIn("!matches!(cause, Failure::Stopped)", failing)
        reason = body_of(store, "pub fn fail_with_reason(")
        self.assertIn("crate::workflow_resilience::redact_summary(reason)", reason)
        executor = body_of(read("src/workflow_transform.rs"), "pub fn execute_transform_claim(")
        self.assertIn("crate::ports::Failure::Stopped", executor)
        self.assertIn("&error.to_string()", executor)
        # In plan mode the step finishes: the stop is only shown.
        self.assertLess(executor.index("if dry_run {"), executor.index("Failure::Stopped"))

    def test_a_reply_cannot_set_what_acts_on_the_studio(self):
        response = read("src/webhook_response.rs")
        reserved = body_of(response, "fn reserved_header(")
        for name in ("set-cookie", "content-type", "content-security-policy", "x-content-type-options",
                     "cache-control", "transfer-encoding", "www-authenticate", "access-control-allow-credentials"):
            self.assertIn(f'"{name}"', reserved)
        self.assertIn('lowered.starts_with("proxy-")', reserved)
        value = body_of(response, "fn header_value_ok(")
        self.assertIn("(0x20..0x7f).contains(&byte)", value)
        self.assertIn('value.starts_with("https://")', value)
        self.assertIn("contains_secret_material(value)", value)
        # What is read back from a stored step is checked again.
        reading = body_of(response, "pub fn reply_from(")
        self.assertIn("valid_header_name(name)", reading)
        self.assertIn("valid_status(*code)", reading)

    def test_webhook_replies_are_sandboxed_by_the_server(self):
        main = read("src/main.rs")
        self.assertIn('starts_with("/api/webhooks/")', main)
        policy = re.search(r'"(sandbox; [^"]+)"', main).group(1)
        for part in ("default-src 'none'", "form-action 'none'", "frame-ancestors 'none'", "base-uri 'none'"):
            self.assertIn(part, policy)
        self.assertNotIn("script-src", policy)
        self.assertNotIn("allow-", policy)
        # The Studio's own pages keep the policy they had.
        self.assertIn("default-src 'self'; frame-ancestors 'none'; object-src 'none'; base-uri 'none'; form-action 'self'", main)

    def test_the_caller_of_a_failed_run_is_not_told_why(self):
        api = read("src/studio_triggers_api.rs")
        # Since Phase 153 the answer is written by `step_answer`; `answer_from_step` starts the run and hands on.
        self.assertIn("step_answer(store, prepared, run_id, started).await", body_of(api, "async fn answer_from_step("))
        answer = body_of(api, "async fn step_answer(")
        self.assertIn('"code": "run_failed"', answer)
        self.assertIn("StatusCode::GATEWAY_TIMEOUT", answer)
        failed = answer[answer.index('"code": "run_failed"') - 200:answer.index('"code": "run_failed"') + 200]
        for leak in ("failure", "error_message", "outputs"):
            self.assertNotIn(leak, failed)
        self.assertIn("ResponseMode::RunSummary => match execute_prepared(store, prepared, true).await", api)

    def test_the_node_editor_offers_the_operations_and_the_answer_mode(self):
        page = read("web/index.html")
        section = page[page.index('<section id="transform-fields"'):]
        section = section[:section.index("</section>")]
        self.assertIn('<optgroup label="Flow">', section)
        for operation in ("stop_error", "respond"):
            self.assertIn(f'<option value="{operation}">', section)
        for field in ("transform-status-code", "transform-content-type", "transform-headers"):
            self.assertRegex(section, rf'<label for="{field}" data-transform-ops="respond"')
        trigger = page[page.index('<section id="trigger-fields"'):]
        trigger = trigger[:trigger.index("</section>")]
        for mode in ("immediately", "respond_node"):
            self.assertIn(f'<option value="{mode}">', trigger)
        editor = read("web/editor.js")
        self.assertIn("FLOW_OPERATIONS.has(operation) ? 29 : VALUE_OPERATIONS.has(operation) ? 28", editor)
        self.assertIn("if (trigger.response_mode) bumpSchema(29)", editor)
        header = page[page.index("<header"):page.index("</header>")]
        self.assertNotIn("transform-", header)
        self.assertNotIn("trigger-response", header)

    def test_the_smoke_is_in_ci_and_the_documents_say_what_is_there(self):
        self.assertIn("python3 tests/studio_phase60_stop_and_respond_smoke.py", read(".github/workflows/phase-0.yml"))
        smoke = read("tests/studio_phase60_stop_and_respond_smoke.py")
        self.assertIn('KEY = "sk-" + "p6Q7" * 6', smoke)
        changelog = read("CHANGELOG.md")
        self.assertRegex(changelog, r"Workflows use schema-\d+ \(28 Studio node kinds\)")
        self.assertIn("(Phase 60)", changelog)
        guide = read("docs/CONSOLIDATION_STUDIO_GUIDE.md")
        section = guide[guide.index("## Phase 60 stopping a run with an error and answering a webhook"):]
        for phrase in ("never retried", "no scripts and no forms", "The reason is not sent", "no CORS preflight"):
            self.assertIn(phrase, section)
        self.assertIn("`stop_error`", read("docs/PARITY_MATRIX.md"))


if __name__ == "__main__":
    unittest.main()
