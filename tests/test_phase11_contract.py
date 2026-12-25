"""Contract checks for model discovery, analytics, and Studio navigation."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseElevenContractTests(unittest.TestCase):
    def test_studio_exposes_discovery_picker_and_analytics(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('id="discover-models"', html)
        self.assertIn('id="discover-models-open"', html)
        self.assertIn('id="analytics-dashboard"', html)
        self.assertIn('id="analytics-kpis"', html)
        self.assertIn('list="registered-model-ids"', html)
        self.assertNotIn("sk-", html)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("Discover Models", editor)
        self.assertIn("Open Analytics Dashboard", editor)
        self.assertIn("model-discovery.js", editor)
        self.assertIn("studio-analytics.js", editor)
        self.assertIn("model-picker.js", editor)
        explorer = (ROOT / "web" / "visual-explorer.js").read_text()
        self.assertIn("analytics", explorer)
        picker = (ROOT / "web" / "model-picker.js").read_text()
        self.assertIn("explorer-badge-${kind}", picker)
        self.assertIn("classification", picker)
        self.assertIn("locality", picker)
        server = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("/model-discovery.js", server)
        self.assertIn("/studio-analytics.js", server)
        self.assertIn("/model-picker.js", server)
        discovery = (ROOT / "src" / "model_discovery_api.rs").read_text()
        self.assertIn("/api/providers/discover", discovery)
        self.assertIn("/api/providers/discover/import", discovery)
        analytics = (ROOT / "src" / "studio_analytics_api.rs").read_text()
        self.assertIn("/api/analytics/summary", analytics)

    def test_guide_documents_discovery_and_analytics(self):
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("Discover Models", guide)
        self.assertIn("Analytics", guide)
        self.assertIn("/api/providers/discover", guide)
        self.assertIn("/api/analytics/summary", guide)


if __name__ == "__main__":
    unittest.main()
