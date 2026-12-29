"""Phase 190: commands an agent may not run, whatever its permission mode."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase190ContractTests(unittest.TestCase):
    def test_it_is_asked_with_the_permission_mode_before_any_tool_runs(self):
        runtime = read("src/agent_runtime.rs")
        start = runtime.index("fn admit(")
        body = runtime[start:runtime.index("\n}\n", start)]
        self.assertTrue(body.index("agent_tools::permits(spec, context.mode)?;") < body.index("command_guard::admit(command)?;"))
        start = runtime.index("async fn execute(")
        self.assertIn("{\n    admit(context, tool, arguments)?;", runtime[start:start + 400])

    def test_every_tool_that_takes_a_command_is_one_that_executes(self):
        """The guard reads `command` of the tools marked as executing."""
        tools = read("src/agent_tools.rs")
        table = tools[tools.index("NATIVE_TOOLS"):tools.index("pub fn spec(")]
        taking = [part for part in table.split("ToolSpec {") if '"command":' in part]
        self.assertEqual(len(taking), 2)
        for part in taking:
            self.assertIn("effect: Effect::Exec", part)

    def test_nothing_turns_it_off(self):
        guard = read("src/command_guard.rs")
        for word in ("std::env", "PermissionMode", "SqliteStore"):
            self.assertNotIn(word, guard)

    def test_it_is_written_down_and_run_in_ci(self):
        steps = [line.strip() for line in read(".github/workflows/phase-0.yml").splitlines()]
        self.assertIn("python3 tests/studio_phase190_command_guard_smoke.py", steps)
        self.assertIn("### Commands an agent may not run (Phase 190)", read("CHANGELOG.md"))
        self.assertIn("## Phase 190: commands an agent may not run", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of the commands an agent may not run (Phase 190)", read("docs/RELEASE_READINESS.md"))


if __name__ == "__main__":
    unittest.main()
