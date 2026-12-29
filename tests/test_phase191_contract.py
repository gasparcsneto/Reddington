"""Phase 191: an agent that goes round in circles is told, and then stopped."""
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase191ContractTests(unittest.TestCase):
    def test_the_loop_ends_before_the_model_is_asked_again(self):
        runtime = read("src/agent_runtime.rs")
        loop = runtime[runtime.index("pub async fn run<F, Fut>("):]
        result_start = loop.index("let (ok, result) = match outcome")
        self.assertLess(loop.index("let outcome = "), result_start)
        dispatched = loop[result_start:]
        self.assertTrue(dispatched.index("calls.push(Invocation {")
                        < dispatched.index("agent_loop_guard::spent(&calls)")
                        < dispatched.index("ask(transcript.prompt)"))

    def test_the_tools_that_wait_exist(self):
        guard, tools = read("src/agent_loop_guard.rs"), read("src/agent_tools.rs")
        waiting = guard[guard.index("const WAITING"):]
        names = re.findall(r'"(\w+)"', waiting[:waiting.index(";")])
        self.assertEqual(len(names), 3)
        for name in names:
            self.assertIn(f'id: "{name}"', tools)

    def test_it_is_written_down_and_run_in_ci(self):
        steps = [line.strip() for line in read(".github/workflows/phase-0.yml").splitlines()]
        self.assertIn("python3 tests/studio_phase191_tool_loop_guard_smoke.py", steps)
        self.assertIn("### An agent that goes round in circles (Phase 191)", read("CHANGELOG.md"))
        self.assertIn("## Phase 191: an agent that goes round in circles", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of stopping an agent that goes round in circles (Phase 191)", read("docs/RELEASE_READINESS.md"))


if __name__ == "__main__":
    unittest.main()
