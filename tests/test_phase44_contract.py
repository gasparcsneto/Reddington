"""Contract checks for token streaming in every node that calls a model."""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]


class Phase44ContractTests(unittest.TestCase):
    def test_dispatch_streams_inside_a_live_scope_and_only_there(self):
        model = (ROOT / "src" / "workflow_model.rs").read_text()
        self.assertIn("pub async fn with_live_tokens", model)
        # Since Phase 52 `dispatch` meters the call and hands it to this body.
        dispatch = model[model.index("async fn dispatch_unmetered("):model.index("pub enum StreamEnd")]
        self.assertRegex(dispatch, r"LIVE_TOKENS\s*\.try_with\(")
        self.assertIn("stream_unmetered(", dispatch)
        # Outside a live scope the plain helper call is unchanged.
        self.assertIn("helper_command(request, false)", dispatch)

    def test_the_worker_scopes_every_model_node_and_keeps_the_step_on_the_heap(self):
        main = (ROOT / "src" / "main.rs").read_text()
        scope = main[main.index("let live_node = match &claimed"):main.index("last_beat = now_ms();", main.index("let live_node"))]
        # Which kinds stream is decided in one place, shared with the claim that announces the attempt.
        relay = (ROOT / "src" / "run_token_relay.rs").read_text()
        streams = relay[relay.index("pub fn streams("):]
        streams = streams[:streams.index("\n}\n")]
        for kind in ("Llm", "Agent", "Crew", "Router", "Compare", "Loop"):
            self.assertRegex(streams, rf"\b{kind}\b")
        self.assertIn("run_token_relay::streams(claim.node.kind)", scope)
        self.assertIn("Box::pin(settle_claim(", scope)
        self.assertIn("with_live_tokens(", scope)
        # The attempt is opened before the step runs and closed after it; dropping it abandons it.
        self.assertLess(scope.index("LiveAttempt::open("), scope.index("attempt.finish()"))
        # Cancelling still drops the whole step, which kills the provider call.
        self.assertRegex(scope, r"_ = token_streams::run_cancelled\(")

    def test_ci_and_docs(self):
        workflow = (ROOT / ".github" / "workflows" / "phase-0.yml").read_text()
        self.assertIn("python3 tests/studio_phase44_streaming_nodes_smoke.py", workflow)
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("## Phase 44 token streaming for every model node", guide)
        self.assertNotIn("call models without streaming", (ROOT / "CHANGELOG.md").read_text())


if __name__ == "__main__":
    unittest.main()
