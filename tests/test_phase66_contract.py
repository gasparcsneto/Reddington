"""Contract checks: a step that did not get an answer does not invent one."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase66ContractTests(unittest.TestCase):
    def test_an_agent_whose_model_failed_has_no_invented_reply(self):
        main = read("src/main.rs")
        agent = main[main.index("let mut used_fallback = false;"):main.index("// Tool loop: run what the model asks for")]
        # The placeholder is used in one place only: when no provider can be called at all.
        self.assertEqual(agent.count("local_agent_reply("), 1)
        self.assertLess(agent.index("simulated = true;"), agent.index("local_agent_reply("))
        self.assertIn("Err(failure) => Err(failure),", agent)
        self.assertNotIn("Err(_) => Ok(", agent)
        self.assertIn('.insert("simulated".into(), serde_json::Value::Bool(true));', main)

    def test_a_failed_candidate_does_not_win(self):
        compare = read("src/workflow_compare.rs")
        dispatch = compare[compare.index("pub async fn dispatch_candidate("):compare.index("pub fn apply_strategy(")]
        self.assertEqual(dispatch.count("local_agent_reply("), 1)
        self.assertEqual(dispatch.count('("error", None)'), 3)

    def test_a_crew_nobody_answered_in_fails(self):
        main = read("src/main.rs")
        crew = main[main.index("async fn run_crew_claim("):main.index("async fn collect_memory(")]
        self.assertIn('if !transcript.is_empty() && transcript.iter().all(|item| item.status != "ok") {\n        return Err(Failure::Transient);', crew)

    def test_a_refused_tool_call_is_not_reported_as_run(self):
        self.assertIn("pub refused: bool,", read("src/agent_tools.rs"))
        runtime = read("src/agent_runtime.rs")
        self.assertIn("let refused = admit(context, &tool, &arguments).is_err();", runtime)
        self.assertIn('"invoked": !call.refused,', read("src/run_agent_steps.rs"))

    def test_outputs_that_are_not_the_result_of_a_call_say_so(self):
        store = read("src/sqlite.rs")
        builtin = store[store.index("} else if builtin {"):]
        self.assertIn('output.insert("simulated".into(), serde_json::Value::Bool(true));', builtin[:700])

    def test_templates_and_preflight(self):
        self.assertIn("byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'", read("src/credential_profiles.rs"))
        self.assertIn('"provider_disabled",', read("src/workflow_preflight.rs"))

    def test_smokes_ask_a_local_stand_in_and_nothing_outside(self):
        for path in ("tests/studio_e2e_consolidation_smoke.py", "tests/studio_phase34_api_smoke.py"):
            source = read(path)
            self.assertIn("from stand_in_model import serving", source, path)
            self.assertNotIn('"base_url": "https://openrouter.ai', source.split("leaky-provider")[0], path)
        self.assertIn("python3 tests/studio_phase66_honest_steps_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 66)", read("CHANGELOG.md"))
        self.assertIn("## Phase 66", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))


if __name__ == "__main__":
    unittest.main()
