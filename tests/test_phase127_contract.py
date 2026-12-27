import unittest
from pathlib import Path


def read(path):
    return (Path(__file__).resolve().parents[1] / path).read_text()


class Phase127Contract(unittest.TestCase):
    def test_child_creation_is_explicit(self):
        api = read("src/harness_api.rs")
        handler = api.split("async fn create_child(", 1)[1].split("async fn list(", 1)[0]
        self.assertIn("operator(&access, &identity)?", handler)
        self.assertIn("harness_of(&provider)?", handler)
        self.assertIn("create_harness_child_thread", handler)
        self.assertNotIn("stream_turn(", handler)
        self.assertNotIn("set_harness_mode(", handler)
        self.assertIn("studio_phase127_harness_children_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("New child", read("web/cloudroom-chat.js"))
        self.assertIn("studio_phase127_harness_children_smoke.py --browser", read(".github/workflows/phase-0.yml"))
