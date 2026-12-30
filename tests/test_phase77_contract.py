"""Contract checks: deactivated nodes, duplicate, copy and paste."""
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase77ContractTests(unittest.TestCase):
    def test_the_flag_is_gated_and_left_out_when_unset(self):
        model = read("src/model.rs")
        self.assertIn('#[serde(default, skip_serializing_if = "std::ops::Not::not")]\n    pub disabled: bool,', model)
        self.assertIn("crate::workflow_disabled::validate_node(node, self.schema_version)?;", model)
        self.assertGreaterEqual(int(re.search(r"pub const MAX_SCHEMA: u32 = (\d+);", model).group(1)), 31)
        module = read("src/workflow_disabled.rs")
        self.assertIn("pub const IR_VERSION: u32 = 31;", module)
        refused = module[module.index("pub fn can_deactivate("):module.index("pub fn validate_node(")]
        for kind in ("Manual", "Trigger", "Condition", "Switch", "Join", "McpPure"):
            self.assertIn(f"NodeKind::{kind}", refused)

    def test_a_deactivated_step_is_settled_before_anything_is_decided(self):
        permission = read("src/permission.rs")
        settle = permission[permission.index("pub(crate) fn settle_run("):permission.index("pub(crate) fn settle_open_runs(")]
        skipped = "if node.disabled && crate::workflow_disabled::can_deactivate(node.kind) {"
        self.assertIn(skipped, settle)
        # Before the kinds that are left to a worker, the mode and the approval.
        for later in ("NodeKind::McpPure | NodeKind::Subworkflow | NodeKind::McpTool", "let mode = effective_mode(&workflow, node);",
                      "requires_approval(mode, class)", "is_plan(mode)"):
            self.assertLess(settle.index(skipped), settle.index(later), later)
        # Every path that makes a step ready goes through that pass.
        store = read("src/sqlite.rs")
        self.assertGreaterEqual(store.count("permission::settle_run(tx, run"), 2)
        self.assertIn("permission::settle_open_runs(&tx, now)?;", store)
        module = read("src/workflow_disabled.rs")
        step = module[module.index("pub(crate) fn settle_step("):module.index("fn received(")]
        self.assertIn('"step.deactivated"', step)
        compact = "".join(step.split())
        self.assertIn("letports=[Port::Main];", compact)
        self.assertIn(
            "finish_step_with_ports(tx,run,node_id,&input,item_mode.then_some(ports.as_slice()),now,",
            compact,
        )
        self.assertNotIn("attach(", step)

    def test_what_reads_a_run_knows_the_event(self):
        self.assertIn('| "step.skipped" | "step.pinned" | "step.deactivated" => "node_completed",', read("src/run_events.rs"))
        timeline = read("src/run_timeline.rs")
        self.assertIn("pub deactivated: bool,", timeline)
        self.assertIn('event.kind == "step.deactivated"', timeline)

    def test_preflight_and_converter(self):
        preflight = read("src/workflow_preflight.rs")
        self.assertEqual(preflight.count("graph.nodes.iter().filter(|node| !node.disabled)"), 3)
        converter = read("src/n8n_convert.rs")
        self.assertIn('let off = source_node.get("disabled") == Some(&json!(true));', converter)
        self.assertIn("written.is_some_and(crate::workflow_disabled::can_deactivate)", converter)
        self.assertIn("return crate::workflow_disabled::IR_VERSION;", converter)

    def test_the_editor_controls(self):
        editor = read("web/editor.js")
        self.assertIn("const CANNOT_DEACTIVATE = ['manual', 'trigger', 'condition', 'switch', 'join', 'mcp_pure']", editor)
        self.assertIn("const CANNOT_COPY = ['manual', 'trigger', 'join', 'mcp_pure']", editor)
        toggle = editor[editor.index("function toggleDeactivated()"):editor.index("function freeNodeId(")]
        self.assertIn("delete node.disabled", toggle)
        self.assertIn("bumpSchema(31)", toggle)
        self.assertIn("ergonomics?.record()", toggle)
        duplicate = editor[editor.index("function duplicateNode()"):editor.index("function copyNode()")]
        self.assertIn("state.doc.edges.push(edgeFrom(incoming.from, copy.id, incoming.from_port, 'main'))", duplicate)
        self.assertIn("ergonomics?.record()", duplicate)
        paste = editor[editor.index("function pasteNode()"):editor.index("function addNode(config)")]
        self.assertIn("bumpSchema(held.schema_version)", paste)
        self.assertIn("addNode(held.node)", paste)
        # The shortcuts stay out of fields, dialogs, the node editor and views without the canvas.
        keys = editor[editor.index("// Node shortcuts act on the canvas only"):]
        keys = keys[:keys.index("\n})")]
        for guard in ("isTypingTarget(event.target)", "['canvas', 'split'].includes(byId('workspace')?.dataset.view)",
                      "document.querySelector('dialog[open]')", "byId('node-editor-modal')?.dataset.open === 'true'"):
            self.assertIn(guard, keys)
        for title in ("Deactivate or Activate Selected Node", "Duplicate Selected Node", "Copy Selected Node", "Paste Node After Selected"):
            self.assertIn(f"title: '{title}'", editor)
        page = read("web/index.html")
        fields = page[page.index('<section id="node-state-fields">'):page.index('<section id="pin-fields">')]
        self.assertIn('id="node-deactivated"', fields)
        self.assertIn('id="duplicate-node"', fields)
        # Nothing was added to the header.
        header = page[page.index("<header"):page.index("</header>")]
        for control in ("node-deactivated", "duplicate-node"):
            self.assertNotIn(control, header)
        self.assertIn('.graph-node[data-deactivated="true"]', read("web/style.css"))
        self.assertIn("clickId('node-deactivated')", read("web/n8n-shell.js"))

    def test_wiring(self):
        self.assertIn("pub mod workflow_disabled;", read("src/lib.rs"))
        self.assertIn('#[path = "durable/phase77.rs"]\nmod phase77;', read("tests/durable.rs"))
        self.assertIn("python3 tests/studio_phase77_node_state_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 77)", read("CHANGELOG.md"))
        self.assertIn("## Phase 77", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of the node controls (Phase 77)", read("docs/RELEASE_READINESS.md"))


if __name__ == "__main__":
    unittest.main()
