"""Contract checks for agent sandboxes per run."""
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]
VARIABLES = ("REDDINGTON_SANDBOX_SCOPE", "REDDINGTON_SANDBOX_REQUIRE", "REDDINGTON_SANDBOX_NETWORK",
             "REDDINGTON_SANDBOX_UID_BASE", "REDDINGTON_SANDBOX_MAX_MB", "REDDINGTON_SANDBOX_IDLE_HOURS")


def source(name):
    return (ROOT / "src" / name).read_text()


def body(text, start):
    text = text[text.index(start):]
    return text[:text.index("\n}\n")]


class Phase53ContractTests(unittest.TestCase):
    def test_the_default_is_the_shared_folder_and_no_requirement(self):
        sandbox = source("sandbox.rs")
        defaults = body(sandbox, "impl Default for Settings")
        for line in ("scope: Scope::Shared", "require: Level::None", "network: true"):
            self.assertIn(line, defaults)
        # Cutting the network without the namespace that cuts it is refused at start.
        self.assertIn("!settings.network && settings.require < Level::Namespaces", sandbox)
        # Every mode loads the settings before the database is opened.
        main = source("main.rs")
        self.assertEqual(main.count("reddington::sandbox::configure()?"), 1)
        self.assertLess(main.index("reddington::sandbox::configure()?"), main.index("SqliteStore::open(path)?"))

    def test_a_command_drops_to_the_sessions_user_and_is_never_spliced(self):
        sandbox = source("sandbox.rs")
        drop = body(sandbox, "fn drop_arguments(")
        for flag in ("--reuid=", "--regid=", "--clear-groups", "--no-new-privs", "--inh-caps=-all", "--bounding-set=-all"):
            self.assertIn(flag, drop)
        line = body(sandbox, "pub fn command_line(")
        # The outer shell names the command and the folder only as its arguments.
        self.assertIn('exec {} /bin/sh -c \\"$0\\"', line)
        self.assertNotIn("{script}\\\"", line)
        for flag in ('"--mount"', '"--pid"', '"--fork"', '"--ipc"', '"--kill-child"'):
            self.assertIn(flag, line)
        # The shell tool asks whether its level is allowed before it runs anything.
        shell = body(source("agent_tools.rs"), "pub async fn shell_run(")
        self.assertLess(shell.index("crate::sandbox::admits(session.level)?"), shell.index("Command::new("))

    def test_a_tool_call_holds_the_sessions_lock_from_before_its_row_is_read(self):
        runtime = source("agent_runtime.rs")
        place = body(runtime, "async fn place(")
        order = [place.index(mark) for mark in ("sandbox::lock(", "open_sandbox(", "sandbox::prepare(", "sandbox::stop_processes(")]
        self.assertEqual(order, sorted(order))
        shell = body(runtime, "async fn shell_tool(")
        # What the command left running dies before the lock is released.
        order = [shell.index(mark) for mark in ("agent_tools::shell_run(&session", "sandbox::stop_processes(&after)", "drop(guard)")]
        self.assertEqual(order, sorted(order))
        files = body(runtime, "async fn file_tool(")
        self.assertLess(files.index("sandbox::owned(&session, &target)?"), files.index("agent_tools::fs_read("))
        self.assertIn("sandbox::hand_over(&session", files)
        # Removing a sandbox keeps the lock until its row, and so its user id, is free.
        discard = body(source("sandbox_api.rs"), "pub(crate) async fn discard(")
        order = [discard.index(mark) for mark in ("sandbox::lock(", "sandbox::remove(", "forget_sandbox(", "drop(guard)")]
        self.assertEqual(order, sorted(order))

    def test_the_schema_and_the_database_file(self):
        sqlite = source("sqlite.rs")
        self.assertLess(sqlite.index("crate::release_gate::migrate(&tx)?"), sqlite.index("crate::sandbox::migrate(&tx)?"))
        self.assertLess(sqlite.index("crate::sandbox::owner_only(path)"), sqlite.index("Connection::open(path)?"))
        sandbox = source("sandbox.rs")
        self.assertIn("pub const SCHEMA_VERSION: i64 = 62;", sandbox)
        self.assertIn("slot INTEGER NOT NULL UNIQUE CHECK(slot BETWEEN 0 AND 999)", sandbox)

    def test_it_is_reachable_and_documented(self):
        self.assertIn('("/api/sandboxes", Viewer, Editor)', source("access_roles.rs"))
        self.assertIn("crate::sandbox_api::sweep_idle(&store).await", source("token_streams.rs"))
        self.assertIn('protection["sandbox"]', source("studio_system.rs"))
        env = (ROOT / ".env.example").read_text()
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        doc = (ROOT / "docs" / "OPERATIONAL_PROTECTION.md").read_text()
        self.assertIn("## Phase 53 agent sandboxes per run", guide)
        self.assertIn("## 10. Agent sandboxes per run (Phase 53)", doc)
        for variable in VARIABLES:
            lines = [line for line in env.splitlines() if variable in line]
            self.assertTrue(lines and all(line.startswith("# ") for line in lines), variable)
            self.assertIn(f"`{variable}`", guide)
        # The limits are stated, not implied.
        for limit in ("not a virtual machine", "No memory limit", "not enforced by the kernel"):
            self.assertIn(limit, doc)
        workflow = (ROOT / ".github" / "workflows" / "phase-0.yml").read_text()
        self.assertIn("          python3 tests/studio_phase53_session_sandbox_smoke.py\n", workflow)
        self.assertIn("python3 tests/studio_phase53_session_sandbox_smoke.py --require-root", workflow)

    def test_the_studio_offers_it_in_the_node_editor_not_the_header(self):
        html = (ROOT / "web" / "index.html").read_text()
        header = html[:html.index('id="system-health-dialog"')]
        self.assertNotIn("sandbox", header.lower())
        self.assertIn('<select id="agent-node-sandbox">', html)
        self.assertIn('id="system-health-sandboxes"', html)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("...(sandbox ? { sandbox } : {}),", editor)
        self.assertIn("byId('agent-node-sandbox').value = binding.sandbox ?? ''", editor)


if __name__ == "__main__":
    unittest.main()
