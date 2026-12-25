"""Contract checks for the prompt library, eval suites, and Studio navigation."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseThirteenContractTests(unittest.TestCase):
    def test_studio_exposes_prompts_picker_and_evals(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('id="prompt-library-panel"', html)
        self.assertIn('id="llm-prompt-picker"', html)
        self.assertIn('id="agent-prompt-picker"', html)
        self.assertIn('id="compare-prompt-picker"', html)
        self.assertIn('id="eval-suites"', html)
        self.assertIn('id="eval-matrix"', html)
        self.assertIn("Run Suite", html)
        self.assertNotIn("sk-", html)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("Open Prompt Library", editor)
        self.assertIn("Open Eval Suites", editor)
        self.assertIn("prompt-library.js", editor)
        self.assertIn("eval-suites.js", editor)
        explorer = (ROOT / "web" / "visual-explorer.js").read_text()
        self.assertIn("Prompts", explorer)
        self.assertIn("Evals", explorer)
        library = (ROOT / "web" / "prompt-library.js").read_text()
        self.assertIn("/api/prompts", library)
        evals = (ROOT / "web" / "eval-suites.js").read_text()
        self.assertIn("/api/evals/suites", evals)
        self.assertIn("standard", evals)
        self.assertIn("abliterated", evals)
        server = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("/prompt-library.js", server)
        self.assertIn("/eval-suites.js", server)
        prompts = (ROOT / "src" / "prompt_library_api.rs").read_text()
        self.assertIn("/api/prompts", prompts)
        self.assertIn("/render", prompts)
        suites = (ROOT / "src" / "eval_suites_api.rs").read_text()
        self.assertIn("/api/evals/suites", suites)
        self.assertIn("/api/evals/runs", suites)

    def test_guide_documents_prompts_and_evals(self):
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("Open Prompt Library", guide)
        self.assertIn("Open Eval Suites", guide)
        self.assertIn("/api/prompts", guide)
        self.assertIn("/api/evals/suites", guide)
        self.assertIn("Prompt Picker", guide)


if __name__ == "__main__":
    unittest.main()
