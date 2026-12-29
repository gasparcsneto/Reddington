"""Contract checks for the agent tool loop, agent memory and skill versions."""
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class Phase38ContractTests(unittest.TestCase):
    def test_native_tools_are_gated(self):
        tools = (ROOT / "src" / "agent_tools.rs").read_text()
        for tool in ("fs_list", "fs_read", "fs_write", "shell_run", "web_fetch", "mcp_call",
                     "memory_read", "memory_write", "memory_search", "memory_delete",
                     "skill_create", "skill_update", "skill_rollback"):
            self.assertIn(f'id: "{tool}"', tools)
        self.assertIn('WORKSPACE_ENV: &str = "REDDINGTON_AGENT_WORKSPACE"', tools)
        self.assertIn('SHELL_ENV: &str = "REDDINGTON_AGENT_SHELL"', tools)
        self.assertIn(".env_clear()", tools)
        self.assertIn("(Effect::Exec, PermissionMode::FullAccess) => Ok(())", tools)
        self.assertIn("canonical.starts_with(root)", tools)

    def test_loop_is_wired_into_the_worker_and_the_trace(self):
        main = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("agent_runtime::prepare(", main)
        self.assertIn("agent_runtime::run(", main)
        self.assertIn("tool_calls: &tool_calls", main)
        runtime = (ROOT / "src" / "agent_runtime.rs").read_text()
        # Admission is decided in one place, before anything runs.
        self.assertIn("agent_tools::permits(spec, context.mode)", runtime)
        self.assertIn("admit(context, tool, arguments)?;", runtime)
        self.assertIn("context.max_iterations", runtime)
        trace = (ROOT / "src" / "run_agent_steps.rs").read_text()
        # A call that was turned down before it ran is not reported as run.
        self.assertIn('"invoked": !call.refused', trace)

    def test_memory_and_skill_versions_are_persisted(self):
        memory = (ROOT / "src" / "agent_memory.rs").read_text()
        self.assertIn("SCHEMA_VERSION: i64 = 54", memory)
        self.assertIn("CREATE TABLE IF NOT EXISTS agent_memories", memory)
        self.assertIn("CREATE TABLE IF NOT EXISTS studio_skill_versions", memory)
        self.assertIn("contains_secret_material(value)", memory)
        runtime = (ROOT / "src" / "agent_runtime.rs").read_text()
        for route in ("/api/agent-tools", "/api/agent-memory", "/api/studio-skills/{id}/versions",
                      "/api/studio-skills/{id}/rollback"):
            self.assertIn(f'"{route}"', runtime)

    def test_editor_docs_and_ci_cover_phase_38(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('id="agent-node-tools"', html)
        self.assertIn('id="agent-node-tool-turns"', html)
        self.assertIn("onSkillVersions", (ROOT / "web" / "visual-explorer.js").read_text())
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("Phase 38 agent tool loop, agent memory, and skill versions", guide)
        workflow = (ROOT / ".github" / "workflows" / "phase-0.yml").read_text()
        self.assertIn("tests/studio_phase38_hermes_agent_smoke.py", workflow)


if __name__ == "__main__":
    unittest.main()
