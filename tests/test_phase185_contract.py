"""Phase 185: a thread's persona begun from the prompt library.

The running check is `studio_phase185_persona_presets_smoke.py`, in a browser; this one needs no server.
"""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase185ContractTests(unittest.TestCase):
    def test_the_dialog_is_served_and_checked(self):
        self.assertIn('include_str!("../web/chat-persona.js")', read("src/main.rs"))
        self.assertIn("import { chatPersona } from './chat-persona.js'", read("web/cloudroom-chat.js"))
        flow = read(".github/workflows/phase-0.yml")
        self.assertIn("node --input-type=module --check < web/chat-persona.js\n", flow)
        self.assertIn("python3 tests/studio_phase185_persona_presets_smoke.py\n", flow)

    def test_no_persona_goes_through_a_one_line_prompt(self):
        """`window.prompt` drops line breaks: opening and saving a persona there changed it."""
        chat = read("web/cloudroom-chat.js")
        self.assertIn("persona.onclick = () => personaDialog.open(session)", chat)
        self.assertNotIn("window.prompt('System prompt", chat)

    def test_it_is_written_down(self):
        self.assertIn("### Limits of a persona begun from the prompt library (Phase 185)", read("docs/RELEASE_READINESS.md"))
        self.assertIn("## Phase 185: a persona begun from the prompt library", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))


if __name__ == "__main__":
    unittest.main()
