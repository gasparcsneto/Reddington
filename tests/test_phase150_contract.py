"""Contract checks: published workflows as MCP tools."""
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def code(path):
    """The module without its unit tests."""
    text = read(path)
    return text[:text.index("#[cfg(test)]\nmod tests {")] if "#[cfg(test)]\nmod tests {" in text else text


class Phase150ContractTests(unittest.TestCase):
    def test_only_what_is_served_is_claimed(self):
        core = code("src/mcp_server.rs")
        self.assertIn('pub const VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26"];', core)
        # Tools and nothing else in the handshake.
        self.assertIn('"capabilities": { "tools": { "listChanged": false } },', core)
        for absent in ('"resources"', '"prompts"', '"logging"', '"completions"'):
            self.assertNotIn(absent, core)
        api = read("src/mcp_server_api.rs")
        served = re.findall(r'^\s+"([a-z/]+)" => ', api[api.index("let result = match method.as_str() {"):], re.M)
        self.assertEqual(served, ["initialize", "ping", "tools/list", "tools/call"])
        self.assertIn("METHOD_NOT_FOUND,", api)
        # No stream and no session: GET and DELETE are refused on both endpoints.
        self.assertEqual(api.count(".get(no_stream)"), 2)
        self.assertEqual(api.count(".delete(no_stream)"), 2)
        self.assertNotIn("text/event-stream", api)
        self.assertNotIn("session-id", api.lower())
        # A batch is refused, an unknown version header too.
        self.assertIn("batches are not supported; send one message per request", core)
        self.assertIn("if !mcp::header_version_ok(version) {", api)

    def test_who_may_call_each_endpoint(self):
        main = read("src/main.rs")
        public = main[main.index("let public = public"):main.index("let protected = Router::new()")]
        protected = main[main.index("let protected = Router::new()"):main.index("identity::authorize,", main.index("let protected = Router::new()"))]
        # One publication is for callers outside; every publication is behind sign-in.
        self.assertIn(".merge(mcp_server_api::public_routes())", public)
        self.assertNotIn("mcp_server_api::management_routes()", public)
        self.assertIn(".merge(mcp_server_api::management_routes())", protected)
        api = read("src/mcp_server_api.rs")
        routes = api[api.index("pub fn management_routes()"):api.index("/// GET would open a stream")]
        self.assertEqual(re.findall(r'"(/mcp[^"]*)"', routes), ["/mcp", "/mcp/{slug}"])
        self.assertIn('("/mcp", Editor, Editor),', read("src/access_roles.rs"))
        self.assertIn('|| path.starts_with("/mcp/")', main)
        # The publication's own key guards its endpoint, before any message is read.
        one = api[api.index("async fn app_endpoint("):api.index("/// Answers one message")]
        self.assertLess(one.index("authorize_published_app(&app, authorization).is_err()"), one.index("serve(store, vec![app], &headers, &body)"))
        self.assertIn("header::WWW_AUTHENTICATE", api)
        # An agent profile's session is not a member.
        every = api[api.index("async fn workspace_endpoint("):api.index("/// One published workflow, for whoever holds its key.")]
        self.assertLess(every.index("!access.operator()"), every.index("list_published_apps"))

    def test_a_call_is_an_ordinary_run_and_the_result_tool_reads_only_its_own(self):
        core = code("src/mcp_server.rs")
        api = read("src/mcp_server_api.rs")
        self.assertIn('pub const RUN_SOURCE: &str = "mcp";', core)
        self.assertIn("move |store| store.submit_mcp_run(&app, payload, started, &run_ref)", api)
        starter = core[core.index("pub fn submit_mcp_run("):core.index("pub fn mcp_started_run(")]
        self.assertIn("let revision = self.published_revision(app)?;", starter)
        self.assertIn("self.set_run_trigger_source(admission.run_id, RUN_SOURCE)?;", starter)
        self.assertRegex(read("src/studio_triggers.rs"), r'"manual" \| "webhook" \| "schedule" \| "api" \| "app" \| "mcp"')
        reader = core[core.index("pub fn mcp_started_run("):]
        # The result tool reads by a random reference, never by the run's number.
        self.assertIn('"SELECT id, workflow_id FROM runs WHERE idempotency_key=?1 AND trigger_source=?2"', reader)
        self.assertIn(".find(|(_, workflow)| workflows.contains(workflow))", reader)
        self.assertIn("None => Err(Error::NotFound),", reader)
        self.assertIn("let mut bytes = [0_u8; 16];", core)
        self.assertIn('"required": ["run_ref"],', core)
        self.assertNotIn("run_id_argument", core + api)
        self.assertIn("idempotency_key: Some(run_ref.to_owned()),", starter)
        # A slug has no underscore, so the result tool's name is never a workflow's.
        self.assertIn('pub const RUN_RESULT_TOOL: &str = "run_result";', core)
        self.assertNotIn("b'_'", read("src/published_apps.rs")[:read("src/published_apps.rs").index("fn reject_secret_text")])
        # An unfinished run is named, not called a failure; one that waits for a person is not waited out.
        self.assertIn('!terminal_state(state) && state != "waiting_human"', core)
        self.assertIn("if !mcp::worth_waiting(&run.state) || Instant::now() >= deadline {", api)
        self.assertIn("const CALL_WAIT: Duration = Duration::from_secs(50);", api)
        unfinished = core[core.index("if !terminal_state(&run.state) {"):core.index("if run.expired_ms.is_some() {")]
        self.assertIn("text_result(text, false)", unfinished)
        self.assertNotIn("tool_error(", unfinished)

    def test_nothing_is_stored_and_no_dependency_is_added(self):
        for path in ("src/mcp_server.rs", "src/mcp_server_api.rs"):
            text = read(path)
            for word in ("CREATE TABLE", "ALTER TABLE", "user_version", "INSERT INTO", "UPDATE "):
                self.assertNotIn(word, text, (path, word))
        manifest = read("Cargo.toml")
        for crate in ("rmcp", "jsonrpc", "mcp-"):
            self.assertNotIn(crate, manifest)
        # The key of a publication is never part of a tool or of the dialog's entry.
        core = code("src/mcp_server.rs")
        self.assertNotIn("auth_env_var", core)
        dialog = read("web/published-apps.js")
        self.assertIn("if (authEnv) server.headers = { Authorization: `Bearer \\${${authEnv}}` }", dialog)

    def test_the_dialog_the_documents_and_ci(self):
        page = read("web/index.html")
        self.assertIn('<button id="publish-copy-mcp" type="button">Copy</button>', page)
        self.assertIn('<pre id="publish-mcp-entry"></pre>', page)
        self.assertLess(page.index('id="publish-curl-chat"'), page.index('id="publish-mcp-entry"'))
        self.assertIn("python3 tests/studio_phase150_mcp_server_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("### Published workflows as MCP tools (Phase 150)", read("CHANGELOG.md"))
        self.assertIn("## Phase 150: published workflows as MCP tools", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of the MCP endpoints (Phase 150)", read("docs/RELEASE_READINESS.md"))
        self.assertIn("Phase 150: published workflows as tools", read("docs/PARITY_MATRIX.md"))
        self.assertIn("| `POST /mcp`, `POST /mcp/{slug}` |", read("README.md"))


if __name__ == "__main__":
    unittest.main()
