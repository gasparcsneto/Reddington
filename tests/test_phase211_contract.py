"""Keep HTTP item reads bounded and exercised by CI."""
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class HttpItemReadContract(unittest.TestCase):
    def test_main_reuses_existing_http_dispatch(self):
        main = (ROOT / "src/main.rs").read_text()
        branch = main.split("claim.node.kind == NodeKind::Http => {", 1)[1].split(
            "claim.node.kind == NodeKind::Memory", 1
        )[0]
        self.assertIn("settle_http_items(store.clone(), claim)", branch)
        self.assertIn("dispatch_http_page(&store, &claim", branch)
        items = main.split("async fn settle_http_items(", 1)[1].split("async fn settle_claim(", 1)[0]
        self.assertLess(items.index("prepare_item_http"), items.index("dispatch_http_page"))
        self.assertRegex(items, r"outputs\s*\.push\(output\)")

    def test_server_check_is_in_ci(self):
        ci = (ROOT / ".github/workflows/phase-0.yml").read_text()
        self.assertIn("python3 tests/studio_phase211_http_item_read_smoke.py", ci)


if __name__ == "__main__":
    unittest.main()
