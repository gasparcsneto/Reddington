"""Contract checks: prompts, preflight, model import and compute hosts."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase74ContractTests(unittest.TestCase):
    def test_starters_go_only_to_an_empty_library(self):
        library = read("src/prompt_library.rs")
        self.assertIn("seed_if_empty(tx, DEFAULT_WORKSPACE)?;", library)
        self.assertIn("seed_if_empty(&tx, &workspace_id)?;", library)
        self.assertIn('"SELECT NOT EXISTS(SELECT 1 FROM prompt_templates WHERE workspace_id=?1)"', library)
        # The only caller left of the seeding itself is the check for an empty library.
        self.assertEqual(library.count("seed_workspace("), 2)

    def test_preflight_warns_of_a_provider_with_no_address(self):
        preflight = read("src/workflow_preflight.rs")
        self.assertIn("&& !crate::agent_profiles::can_dispatch(provider)", preflight)
        self.assertIn('"provider_not_callable",', preflight)
        warning = preflight[preflight.index("} else if provider.kind != crate::model_providers::ProviderKind::Acp"):]
        self.assertLess(warning.index('"warn",'), warning.index('"provider_not_callable",'))

    def test_one_model_does_not_drop_the_import(self):
        discovery = read("src/model_discovery.rs")
        self.assertIn('runtime == "llama.cpp" && locality == Locality::Local && loopback_url(&openai)', discovery)
        self.assertIn("if let Err(error) = draft.validate() {", discovery)
        self.assertNotIn("draft.validate()?;\n        drafts.push(draft);", discovery)
        page = read("web/model-discovery.js")
        self.assertIn("left.map(item => item.reason)", page)
        self.assertNotIn("duplicate${skipped === 1", page)

    def test_a_host_is_read_only_as_far_as_the_call_accepts(self):
        compute = read("src/compute.rs")
        remote = compute[compute.index("pub async fn remote("):compute.index("fn tail(")]
        self.assertIn(".take(max_stdout as u64 + 1)", remote)
        self.assertIn(".take(MAX_STDERR_READ)", remote)
        self.assertIn("tokio::try_join!(read_stdout, read_stderr)?", remote)
        self.assertNotIn("wait_with_output", remote)

    def test_a_running_command_keeps_its_session_in_use(self):
        api = read("src/compute_api.rs")
        run = api[api.index("tokio::pin!(running);"):]
        self.assertIn("tokio::time::interval(std::time::Duration::from_secs(20));", run)
        self.assertIn("_ = beat.tick() => {", run)
        self.assertIn("store.touch_compute_session(session.id, now_ms())", run)

    def test_wiring(self):
        self.assertIn("python3 tests/studio_phase74_prompts_and_preflight_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 74)", read("CHANGELOG.md"))
        self.assertIn("## Phase 74", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Recorded in Phase 74 and not fixed", read("docs/RELEASE_READINESS.md"))


if __name__ == "__main__":
    unittest.main()
