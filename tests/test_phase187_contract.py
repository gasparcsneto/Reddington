"""Phase 187: a prompt of the library put into a chat message where it is written."""
import json
import shutil
import subprocess
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase187ContractTests(unittest.TestCase):
    def test_the_list_is_served_and_checked(self):
        self.assertIn('include_str!("../web/chat-snippets.js")', read("src/main.rs"))
        flow = read(".github/workflows/phase-0.yml")
        self.assertIn("node --input-type=module --check < web/chat-snippets.js\n", flow)
        self.assertIn("python3 tests/studio_phase187_chat_snippets_smoke.py\n", flow)
        page = read("web/index.html")
        self.assertIn('id="cloudroom-snippets" class="cloudroom-snippets" role="listbox"', page)
        self.assertIn('aria-controls="cloudroom-snippets"', page)

    @unittest.skipUnless(shutil.which("node"), "node is not installed")
    def test_where_a_slash_begins_a_word(self):
        script = """
          const { slashWord, snippets } = await import(process.argv[1])
          const words = [['/', 1], ['/ab', 3], ['say /ab', 7], ['line\\n/ab', 8], ['/ab cd', 3], ['/ab cd', 6],
            ['and/or', 6], ['/usr/bin', 8], ['1/2', 3], ['', 0], ['/ ', 2]].map(([text, caret]) => slashWord(text, caret))
          const item = (id, name, user_template) => ({ id, name, user_template })
          const all = [item('p-one', 'Beta', 'b'), item('alpha', 'Zed', 'z'), item('p-two', 'An alphabet', 'a'),
            item('p-three', 'Alpha persona', ' {{message}} {{more}} '), item('p-four', 'Gamma', 'g')]
          const many = Array.from({ length: 12 }, (_, index) => item(`m${index}`, `Many ${index}`, 'm'))
          console.log(JSON.stringify({ words, alpha: snippets(all, 'ALPHA').map(found => found.id),
            every: snippets(all).map(found => found.id), none: snippets(all, 'qq').length, many: snippets(many).length,
            nothing: snippets(undefined, 'a') }))
        """
        done = subprocess.run(["node", "--input-type=module", "-e", script, "--", (ROOT / "web" / "chat-snippets.js").as_uri()],
                              capture_output=True, text=True, timeout=30)
        self.assertEqual(done.returncode, 0, done.stderr)
        seen = json.loads(done.stdout)
        self.assertEqual(seen["words"], [
            {"start": 0, "letters": ""}, {"start": 0, "letters": "ab"}, {"start": 4, "letters": "ab"},
            {"start": 5, "letters": "ab"}, {"start": 0, "letters": "ab"}, None, None, None, None, None, None])
        self.assertEqual(seen["alpha"], ["alpha", "p-two"])
        self.assertEqual(seen["every"], ["p-two", "p-one", "p-four", "alpha"])
        self.assertEqual((seen["none"], seen["many"], seen["nothing"]), (0, 8, []))

    def test_it_is_written_down(self):
        self.assertIn("(Phase 187)", read("CHANGELOG.md"))
        self.assertIn("## Phase 187: a prompt of the library put into a chat message", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of a library prompt put into a chat message (Phase 187)", read("docs/RELEASE_READINESS.md"))


if __name__ == "__main__":
    unittest.main()
