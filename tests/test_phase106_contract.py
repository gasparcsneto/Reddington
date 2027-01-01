"""Contract checks: the metrics page."""
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def code(path):
    """The module without its unit tests."""
    text = read(path)
    return text[:text.index("#[cfg(test)]")] if "#[cfg(test)]" in text else text


class Phase106ContractTests(unittest.TestCase):
    def test_the_page_is_served_with_the_access_of_system_health(self):
        api = read("src/studio_system_api.rs")
        self.assertIn('.route("/api/system/metrics", get(system_metrics))', api)
        handler = api[api.index("async fn system_metrics("):api.index("async fn system_self_check(")]
        health = api[api.index("async fn system_health("):api.index("async fn system_metrics(") if api.index("async fn system_health(") < api.index("async fn system_metrics(") else None]
        # The same check, before anything is read.
        self.assertIn("operator(&access, &identity)?;", health)
        self.assertLess(handler.index("operator(&access, &identity)?;"), handler.index("reddington::metrics::collect("))
        self.assertIn("(CONTENT_TYPE, reddington::metrics::CONTENT_TYPE)", handler)
        self.assertIn('pub const CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";', code("src/metrics.rs"))
        self.assertIn('assert_eq!(required_role("GET", "/api/system/metrics"), Viewer);', read("src/access_roles.rs"))
        self.assertIn("reddington::metrics::mark_start();", read("src/main.rs"))
        self.assertIn("pub mod metrics;", read("src/lib.rs"))

    def test_no_label_is_a_name_a_user_chose_and_no_query_reads_content(self):
        metrics = code("src/metrics.rs")
        # Label names are written in the code; these are all of them.
        samples = re.findall(r'\.sample\(\s*&\[(.*?)\]', metrics, re.S)
        labels = {name for sample in samples for name in re.findall(r'\(\s*"([a-z_]+)"', sample)}
        self.assertEqual(labels, {"version", "workflow_schema", "state", "status", "direction", "event", "what"})
        self.assertGreaterEqual(len(samples), 9)
        # Every query is a count or a sum; none names a column that holds what runs carried or users named.
        queries = re.findall(r'"(SELECT [^"]+)"', metrics)
        self.assertEqual(len(queries), 3)
        for query in queries:
            self.assertRegex(query, r"COUNT\(\*\)|SUM\(")
            for column in ("input", "output", "failure", "workflow_id", "workspace_id", "name", "payload", "message", "prompt "):
                self.assertNotIn(column, query, query)
        for word in ("std::env", "api_key", "base_url"):
            self.assertNotIn(word, metrics)
        # A family is declared once and names are checked where they are written.
        self.assertIn('assert!(valid_name(name), "not a metric name: {name}");', metrics)
        self.assertIn('assert!(self.families.insert(name), "declared twice: {name}");', metrics)
        families = re.findall(r'"(reddington_[a-z_]+)",', metrics)
        self.assertEqual(len(families), len(set(families)))
        self.assertEqual(len(families), 20)
        for name in families:
            counter = bool(re.search(rf'"{name}",\s*Kind::Counter\b', metrics))
            self.assertEqual(counter, name.endswith("_total"), name)

    def test_the_database_size_counts_the_log(self):
        system = code("src/studio_system.rs")
        size = system[system.index("pub(crate) fn database_size("):]
        self.assertIn('format!("{path}-wal")', size[:500])

    def test_page_link_ci_and_docs(self):
        page = read("web/index.html")
        dialog = page[page.index('<dialog id="system-health-dialog"'):page.index('<dialog id="preflight-health"')]
        self.assertIn('<a id="system-health-metrics" href="/api/system/metrics" target="_blank" rel="noopener">', dialog)
        self.assertIn("python3 tests/studio_phase106_metrics_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 106)", read("CHANGELOG.md"))
        self.assertIn("## Phase 106: metrics for a monitoring system", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of the metrics page (Phase 106)", read("docs/RELEASE_READINESS.md"))
        guide = read("docs/CONSOLIDATION_STUDIO_GUIDE.md")
        table = guide[guide.index("## Phase 106: metrics for a monitoring system"):guide.index("## Phase 105: a keep count for run data")]
        for name in re.findall(r'"(reddington_[a-z_]+)",', code("src/metrics.rs")):
            self.assertIn(f"`{name}", table, name)


if __name__ == "__main__":
    unittest.main()
