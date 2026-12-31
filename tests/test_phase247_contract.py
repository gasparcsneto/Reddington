"""Workflow Chat provenance is shared by both admission paths."""

from pathlib import Path
import unittest


ROOT = Path(__file__).resolve().parents[1]


class MessageSearchContract(unittest.TestCase):
    def test_turn_admission_records_origin_in_the_run_transaction(self):
        api = (ROOT / "src/studio_chat_api.rs").read_text()
        store = (ROOT / "src/sqlite.rs").read_text()
        admission = store.split("let run_id = enqueue_run(&tx", 1)[1].split("tx.commit()?;", 1)[0]
        self.assertEqual(api.count("admit_workflow_chat_run("), 3)
        self.assertIn("store.submit_chat_run(", api)
        self.assertIn("chat_run_origin::record(&tx", admission)

    def test_search_uses_a_registered_read_tool_and_live_local_smoke(self):
        tools = (ROOT / "src/agent_tools.rs").read_text()
        new_tool = tools.split('id: "session_message_search"', 1)[1].split("ToolSpec", 1)[0]
        self.assertIn("effect: Effect::Read", new_tool)
        self.assertIn("untrusted data", new_tool)
        ci = (ROOT / ".github/workflows/phase-0.yml").read_text()
        self.assertIn("tests/studio_phase247_session_search_smoke.py", ci)


if __name__ == "__main__":
    unittest.main()
