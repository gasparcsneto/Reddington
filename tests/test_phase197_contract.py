"""Keep the feed mode registered on both surfaces and in CI."""

from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


def read(file):
    return (ROOT / file).read_text()


class FeedReaderContract(unittest.TestCase):
    def test_visual_mode_and_agent_catalog(self):
        self.assertIn('<option value="feed">RSS or Atom Feed</option>', read("web/index.html"))
        self.assertIn("markdown|text|links|metadata|feed", read("src/agent_tools.rs"))
        self.assertIn('ExtractMode::Feed => &["text", "markdown", "links", "feed_entries"]',
                      read("src/workflow_web_extract.rs"))

    def test_feed_reuses_the_existing_http_guard(self):
        helper = read("integrations/web_extract.py")
        self.assertIn("opener = guarded_opener(_NoRedirect, allow_private=allow_local())", helper)
        self.assertIn('fetch_html(url, timeout_s, extra_headers, feed=mode == "feed")', helper)
        self.assertIn('raise ValueError("feed DTDs are not allowed")', helper)

    def test_ci_and_partial_status(self):
        smoke = "python3 tests/studio_phase197_rss_read_smoke.py"
        steps = [line.strip() for line in read(".github/workflows/phase-0.yml").splitlines()]
        self.assertIn(smoke, steps)
        self.assertIn(smoke + " --browser", steps)
        self.assertIn("| GraphQL, RSS Read, SSH, Git, LDAP, Execute Command nodes | Partial |",
                      read("docs/PARITY_MATRIX.md"))


if __name__ == "__main__":
    unittest.main()
