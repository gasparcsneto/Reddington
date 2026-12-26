"""Contract checks for compute hosts over SSH."""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]
TOOLS = ("compute_hosts", "compute_request", "compute_run", "compute_logs", "compute_push", "compute_pull")


def source(name):
    return (ROOT / "src" / name).read_text()


def body(text, start):
    text = text[text.index(start):]
    return text[:text.index("\n}\n")]


class Phase54ContractTests(unittest.TestCase):
    def test_a_host_holds_no_key_and_no_path(self):
        compute = source("compute.rs")
        table = compute[compute.index("CREATE TABLE IF NOT EXISTS compute_hosts("):compute.index("CREATE TABLE IF NOT EXISTS compute_sessions(")]
        self.assertIn("identity_file_env TEXT NOT NULL", table)
        for column in ("private_key", "password", "passphrase", "identity_file TEXT", "key_path"):
            self.assertNotIn(column, table)
        # The draft refuses fields it does not know, and the path is resolved only when a call is made.
        draft = compute[:compute.index("pub struct HostDraft")]
        self.assertTrue(draft.rstrip().endswith("#[serde(deny_unknown_fields)]"))
        self.assertEqual(compute.count("std::env::var(&host.identity_file_env)"), 1)
        self.assertIn("std::env::var(&host.identity_file_env)", body(compute, "pub fn target("))
        host = body(compute, "pub struct Host {")
        self.assertNotIn("key_path", host)

    def test_ssh_trusts_only_the_pinned_key_and_asks_nothing(self):
        compute = source("compute.rs")
        arguments = body(compute, "pub fn ssh_arguments(")
        for option in ('"-F", "/dev/null"', "BatchMode=yes", "IdentitiesOnly=yes", "IdentityAgent=none",
                       "StrictHostKeyChecking=yes", "GlobalKnownHostsFile=/dev/null", "UpdateHostKeys=no",
                       "PasswordAuthentication=no", "KbdInteractiveAuthentication=no", "ClearAllForwardings=yes"):
            self.assertIn(option, arguments)
        # The host is the last argument, after `--`.
        self.assertTrue(arguments.rstrip().endswith('arguments.extend(["--".into(), target.host.clone()]);\n    arguments'))
        remote = body(compute, "pub async fn remote(")
        self.assertIn(".env_clear()", remote)
        self.assertIn('format!("exec sh -c {}", quote(script))', remote)
        self.assertIn("connection_failure(&stderr)", remote)
        # ssh's own words never reach an answer when the connection fails.
        failure = body(compute, "fn connection_failure(")
        self.assertIn("-> &'static str", failure)
        self.assertEqual(failure.count("stderr"), 2)  # the parameter and the one place it is searched
        pinned = body(compute, "fn pinned_key_file(")
        for needle in (".mode(0o700)", ".create_new(true)", ".mode(0o600)"):
            self.assertIn(needle, pinned)

    def test_only_the_api_opens_a_session(self):
        runtime = source("agent_runtime.rs")
        tools = source("agent_tools.rs")
        for tool in TOOLS:
            self.assertIn(f'id: "{tool}"', tools)
        entry = tools[tools.index('id: "compute_run"'):]
        self.assertIn("effect: Effect::Exec", entry[:entry.index("},")])
        # No agent path calls the grant; the API and its tests are the only callers.
        self.assertNotIn("grant_compute_session", runtime)
        self.assertNotIn("grant_compute_session", tools)
        self.assertEqual(source("compute_api.rs").count("store.grant_compute_session("), 1)
        for name in sorted((ROOT / "src").glob("*.rs")):
            # A rental a person approved opens its session too (Phase 55 checks that path).
            if name.name not in ("compute.rs", "compute_api.rs", "compute_rental.rs"):
                self.assertNotIn("grant_compute_session", name.read_text(), name.name)
        # Every tool but the list and the request goes through the live-session check.
        tool = body(runtime, "async fn compute_tool(")
        self.assertEqual(tool.count("store.use_compute_session("), 1)
        self.assertLess(tool.index('if tool == "compute_request"'), tool.index("store.use_compute_session("))
        self.assertLess(tool.index("store.use_compute_session("), tool.index("compute::target(&host)"))

    def test_one_live_session_per_host_is_a_rule_of_the_table(self):
        compute = source("compute.rs")
        self.assertRegex(compute, r"CREATE UNIQUE INDEX IF NOT EXISTS compute_sessions_one_active\s+ON compute_sessions\(workspace_id,host_id\) WHERE status='active'")
        use = body(compute, "pub fn use_compute_session(")
        for needle in ("host.enabled", "now < *expires", "host.idle_minutes"):
            self.assertIn(needle, use)

    def test_an_ended_session_is_cleaned_on_the_host_and_retried(self):
        api = source("compute_api.rs")
        finish = body(api, "pub(crate) async fn finish(")
        self.assertLess(finish.index("store.end_compute_session("), finish.index("compute::stop_jobs("))
        self.assertIn("store.mark_compute_session_cleaned(", finish)
        sweep = body(api, "pub(crate) async fn sweep(")
        self.assertIn("store.uncleaned_compute_sessions(", sweep)
        self.assertIn("store.due_compute_sessions(", sweep)
        self.assertIn("crate::compute_api::sweep(&store).await", source("token_streams.rs"))

    def test_routes_roles_schema_and_ci(self):
        roles = source("access_roles.rs")
        self.assertIn('("/api/compute", Viewer, Owner)', roles)
        self.assertIn('("/api/compute/sessions", Viewer, Editor)', roles)
        main = source("main.rs")
        self.assertIn(".merge(compute_api::routes())", main)
        self.assertIn("pub const SCHEMA_VERSION: i64 = 63;", source("compute.rs"))
        workflow = (ROOT / ".github" / "workflows" / "phase-0.yml").read_text()
        self.assertIn("python3 tests/studio_phase54_ssh_compute_smoke.py", workflow)
        self.assertIn("openssh-client", (ROOT / "Dockerfile").read_text())

    def test_the_studio_section_and_the_documents(self):
        hub = (ROOT / "web" / "integrations-hub.js").read_text()
        self.assertIn("computeSection(compute, rented)", hub)
        self.assertIn("get(scoped('/api/compute'))", hub)
        # No field of the form takes a key: only the variable's name.
        section = hub[hub.index("function computeSection("):hub.index("function packageSection(")]
        self.assertIn("identity_file_env", section)
        self.assertIsNone(re.search(r"type: 'password'|private_key", section))
        self.assertNotIn("compute", (ROOT / "web" / "index.html").read_text().split("<main", 1)[0].lower())
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("## Phase 54 compute hosts over SSH", guide)
        for tool in TOOLS:
            self.assertIn(f"`{tool}`", guide)
        protection = (ROOT / "docs" / "OPERATIONAL_PROTECTION.md").read_text()
        self.assertIn("## 11. Compute hosts over SSH (Phase 54)", protection)
        self.assertIn("COMPUTE_GPU_KEY_FILE", (ROOT / ".env.example").read_text())


if __name__ == "__main__":
    unittest.main()
