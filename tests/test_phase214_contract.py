"""A mutating item keeps the durable dispatcher and its transport timeout."""
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class HttpItemReceiptContract(unittest.TestCase):
    def test_mutations_settle_without_the_read_batch_timeout(self):
        main = (ROOT / "src/main.rs").read_text()
        items = main.split("async fn settle_http_items(", 1)[1].split("async fn settle_claim(", 1)[0]
        self.assertIn("dispatch_http_page(&store,&claim,&request,scope.as_deref()", "".join(items.split()))
        self.assertIn("batch.await", items)
        self.assertLess(items.index("if mutating {"), items.index("tokio::time::timeout"))

    def test_real_worker_receipt_check_is_in_ci(self):
        ci = (ROOT / ".github/workflows/phase-0.yml").read_text()
        self.assertIn("python3 tests/studio_phase214_http_item_receipt_smoke.py", ci)


if __name__ == "__main__":
    unittest.main()
