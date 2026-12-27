"""Contract checks: sandbox allowance and slots."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase75ContractTests(unittest.TestCase):
    def test_what_cannot_be_read_is_not_skipped(self):
        sandbox = read("src/sandbox.rs")
        usage = sandbox[sandbox.index("pub fn usage("):sandbox.index("pub fn measure(")]
        self.assertIn("Err(error) if gone(&error) => continue,\n            Err(_) => return None,", usage)
        self.assertIn("let Ok(entry) = entry else {\n                return None;", usage)
        self.assertNotIn("entries.flatten()", usage)
        self.assertNotIn("else {\n            continue;", usage)

    def test_ended_runs_make_room_only_when_slots_run_short(self):
        sandbox = read("src/sandbox.rs")
        self.assertIn("pub const CROWDED_SLOTS: u32 = SLOTS / 10 * 9;", sandbox)
        crowded = sandbox[sandbox.index("pub fn crowded_sandboxes("):sandbox.index("pub fn forget_sandbox(")]
        self.assertIn("if held < CROWDED_SLOTS {\n            return Ok(Vec::new());", crowded)
        self.assertIn("run_id IS NOT NULL AND session_key NOT LIKE 'chat-%'", crowded)
        self.assertIn("r.finished_ms IS NULL", crowded)
        api = read("src/sandbox_api.rs")
        sweep = api[api.index("pub(crate) async fn sweep_idle("):]
        self.assertIn("store.crowded_sandboxes(25)", sweep)
        self.assertLess(sweep.index("store.idle_sandboxes(before, 25)"), sweep.index("store.crowded_sandboxes(25)"))

    def test_wiring(self):
        self.assertIn("python3 tests/studio_phase75_sandbox_slots_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 75)", read("CHANGELOG.md"))
        self.assertIn("## Phase 75", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Recorded in Phase 75 and not fixed", read("docs/RELEASE_READINESS.md"))


if __name__ == "__main__":
    unittest.main()
