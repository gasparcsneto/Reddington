"""Phase 189: an earlier message of a chat thread, edited."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase189ContractTests(unittest.TestCase):
    def test_it_is_asked_before_later_messages_go(self):
        page = read("web/cloudroom-chat.js")
        start = page.index("async function editEarlier(")
        body = page[start:page.index("\n  }\n", start)]
        self.assertTrue(body.index("emptyBox()") < body.index("window.confirm(") < body.index("backToTheBox("))
        self.assertIn("messages.at(-1).id", body)

    def test_it_is_written_down_and_run_in_ci(self):
        steps = [line.strip() for line in read(".github/workflows/phase-0.yml").splitlines()]
        self.assertIn("python3 tests/studio_phase189_edit_message_smoke.py", steps)
        self.assertIn("python3 tests/studio_phase189_edit_message_smoke.py --browser", steps)
        self.assertIn("### An earlier message of a thread, edited (Phase 189)", read("CHANGELOG.md"))
        self.assertIn("## Phase 189: an earlier message of a thread, edited", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of editing an earlier chat message (Phase 189)", read("docs/RELEASE_READINESS.md"))
        row = next(line for line in read("docs/PARITY_MATRIX.md").splitlines() if line.startswith("| Message editing"))
        self.assertIn("| Partial |", row)
        self.assertIn("Not on harness threads", row)


if __name__ == "__main__":
    unittest.main()
