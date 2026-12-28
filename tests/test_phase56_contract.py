"""Contract of Phase 56: harness sessions in chat threads."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def source(name):
    return (ROOT / "src" / name).read_text()


def function(text, start, end="\n}\n"):
    text = text[text.index(start):]
    return text[:text.index(end)]


class Phase56Contract(unittest.TestCase):
    def test_what_may_run_is_the_operators_and_never_a_request(self):
        harness = source("harness.rs")
        api = source("harness_api.rs")
        self.assertIn('pub const FILE_ENV: &str = "REDDINGTON_HARNESSES";', harness)
        self.assertIn('pub const HERMES: &str = "hermes_acp";', harness)
        # The web process reads no command, program path or variable value from a request.
        for needle in ("Command::new", "std::env::var", "command:"):
            self.assertNotIn(needle, api)
        for route in ('"/api/harnesses"', '"/api/chat/sessions/{id}/harness"',
                      '"/api/chat/sessions/{id}/harness/permissions/{request_id}"'):
            self.assertIn(route, api)
        main = source("main.rs")
        self.assertEqual(main.count("reddington::harness::configure()?"), 1)
        self.assertLess(main.index("reddington::sandbox::configure()?"), main.index("reddington::harness::configure()?"))
        self.assertLess(main.index("reddington::harness::configure()?"), main.index("SqliteStore::open(path)?"))
        self.assertIn(".merge(harness_api::routes())", main)

    def test_a_turn_runs_in_the_threads_sandbox_with_a_bare_environment(self):
        harness = source("harness.rs")
        turn = function(harness, "pub async fn turn")
        self.assertLess(turn.index("admits(input.session.level)?"), turn.index("sandbox::command_line("))
        for needle in (".env_clear()", ".process_group(0)", ".kill_on_drop(true)"):
            self.assertIn(needle, turn)
        api = source("harness_api.rs")
        place = function(api, "async fn place")
        order = ["harness::admits(level)?", "sandbox::lock(", "store.open_sandbox(", "sandbox::prepare(", "sandbox::stop_processes("]
        positions = [place.index(item) for item in order]
        self.assertEqual(positions, sorted(positions))
        stream = function(api, "pub(crate) async fn stream_turn")
        self.assertLess(stream.index("reservation.matches("), stream.index("harness::admits(sandbox::offered())?"))
        self.assertLess(stream.index("harness::admits(sandbox::offered())?"), stream.index("place("))
        self.assertIn("sandbox::stop_processes(", stream)
        chat = source("studio_chat_api.rs")
        admit = function(chat, "async fn admit_user_message")
        self.assertLess(admit.index("db(store, move |store|"), admit.index("Turn::claim("))
        self.assertLess(admit.index("Turn::claim("), admit.index("store.insert_chat_message("))
        self.assertLess(admit.index("Turn::claim("), admit.index("store.insert_budgeted_harness_user_message("))

    def test_the_client_offers_the_harness_nothing_and_grants_one_call_at_a_time(self):
        harness = source("harness.rs")
        self.assertIn('"clientCapabilities": {},', harness)
        self.assertIn('"protocolVersion": 1,', harness)
        self.assertIn('"code": -32601', harness)
        outcome = function(harness, "pub fn outcome")
        self.assertIn('if allow { "allow_once" } else { "reject_once" }', outcome)
        self.assertNotIn("always", outcome)
        # The card a person sees carries names and kinds; option ids stay on the server.
        card = function(source("harness_api.rs"), "fn card")
        self.assertNotIn("option.id", card)
        self.assertNotIn("optionId", card)

    def test_a_reply_is_scrubbed_on_the_only_path_that_skips_the_secret_check(self):
        chat = source("studio_chat.rs")
        self.assertIn("pub(crate) fn insert_chat_message_scrubbed(", chat)
        callers = [name.name for name in (ROOT / "src").glob("*.rs") if "insert_chat_message_scrubbed(" in name.read_text()]
        self.assertEqual(sorted(callers), ["harness.rs", "studio_chat.rs"])
        reply = function(source("harness.rs"), "pub fn insert_harness_reply", "\n    }\n")
        self.assertLess(reply.index("scrub(&insert.content"), reply.index("self.insert_chat_message_scrubbed("))
        hook_callers = [name.name for name in (ROOT / "src").glob("*.rs") if "insert_chat_message_with(" in name.read_text()]
        self.assertEqual(sorted(hook_callers), ["harness.rs", "studio_chat.rs"])
        terminal = function(source("harness.rs"), "pub fn finish_harness_turn_with_reply", "\n    }\n")
        self.assertLess(terminal.index("scrub(&insert.content"), terminal.index("self.insert_chat_message_with("))
        user = function(chat, "pub fn insert_budgeted_harness_user_message", "\n    }\n")
        self.assertLess(user.index("contains_secret_material"), user.index("self.insert_chat_message_with("))
        for name in ("pub fn insert_harness_user_message", "pub fn insert_queued_harness_user_message"):
            wrapper = function(chat, name, "\n    }\n")
            self.assertIn("self.insert_budgeted_harness_user_message(", wrapper)
        self.assertIn('#[serde(skip)]\n    pub acp_session_id: Option<String>,', source("harness.rs"))

    def test_the_chat_routes_a_harness_thread_and_keeps_the_others(self):
        chat = source("studio_chat_api.rs")
        self.assertIn("crate::harness_api::stream_turn(", chat)
        self.assertIn("crate::harness_api::forget(", chat)
        self.assertIn("multimodal_context", chat)
        self.assertIn("crate::harness_api::sweep(&store).await", source("token_streams.rs"))
        self.assertIn("AND session_key NOT LIKE 'chat-%'", source("sandbox.rs"))
        self.assertIn('("/api/harnesses", Viewer, Owner),', source("access_roles.rs"))
        # Every other place that takes a model provider still refuses a harness.
        for name in ("studio_arena.rs", "workflow_model.rs"):
            self.assertRegex(source(name), r"Acp|acp")

    def test_the_schema_and_the_operator_route_for_hermes(self):
        self.assertIn("pub const SCHEMA_VERSION: i64 = 65;", source("harness.rs"))
        self.assertIn("crate::harness::migrate(&tx)?", source("sqlite.rs"))
        self.assertIn("SCHEMA_VERSION: i64 = crate::chat_run_origin::SCHEMA_VERSION", source("sqlite.rs"))
        # The operator-run Hermes route is a different program: this client is Rust and starts no helper.
        for name in ("harness.rs", "harness_api.rs"):
            self.assertNotIn("python", source(name).lower())

    def test_the_web_wires_events_without_new_header_controls(self):
        chat = (ROOT / "web" / "cloudroom-chat.js").read_text()
        for needle in ("'/api/harnesses'", "name === 'permission'", "name === 'permission_resolved'", "name === 'tool'",
                       "cloudroom-harness-mode", "node.kind === 'harness_tool'", "{ allow }"):
            self.assertIn(needle, chat)
        self.assertNotIn("innerHTML", chat)
        page = (ROOT / "web" / "index.html").read_text()
        self.assertNotIn("cloudroom-harness", page)

    def test_ci_documents_and_the_stand_in_harness(self):
        workflow = (ROOT / ".github" / "workflows" / "phase-0.yml").read_text()
        self.assertIn("python3 tests/studio_phase56_harness_chat_smoke.py\n", workflow)
        self.assertIn("python3 tests/studio_phase56_harness_chat_smoke.py --require-root", workflow)
        changelog = (ROOT / "CHANGELOG.md").read_text()
        self.assertIn("SQLite `user_version` is 73.", changelog)
        self.assertIn("(Phase 56)", changelog)
        self.assertIn("Phase 56", (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text())
        protection = (ROOT / "docs" / "OPERATIONAL_PROTECTION.md").read_text()
        self.assertIn("## 13. Harness sessions in chat (Phase 56)", protection)
        self.assertIn("Hermes isolation gate is not closed", protection)
        adr = (ROOT / "docs" / "decisions" / "0024-harness-sessions-in-chat.md").read_text()
        self.assertIn("0005", adr)
        example = (ROOT / ".env.example").read_text()
        for name in ("REDDINGTON_HARNESSES", "REDDINGTON_HARNESS_REQUIRE", "REDDINGTON_HARNESS_IDLE_DAYS"):
            self.assertIn(f"# {name}=", example)
        fake = (ROOT / "tests" / "fake_acp_harness.py").read_text()
        self.assertIn("session/request_permission", fake)


if __name__ == "__main__":
    unittest.main()
