"""Contract checks for the editor fixes of the whole-codebase review."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def function(source, opening):
    start = source.index(opening)
    return source[start:source.index("\n}\n", start)]


class Phase65ContractTests(unittest.TestCase):
    def test_a_hover_button_acts_on_its_own_node(self):
        shell = read("web/n8n-shell.js")
        actions = shell[shell.index("actions.className = 'node-hover-actions'"):shell.index("element.append(actions)")]
        self.assertLess(actions.index("element.click()"), actions.index("handler()"))
        self.assertIn("if (getSelected?.()?.id !== element.dataset.node) return", actions)

    def test_run_input_and_workflow_json_are_not_inside_the_node_editor(self):
        html = read("web/index.html")
        dialog = html[html.index('<dialog id="workflow-io-dialog"'):]
        dialog = dialog[:dialog.index("</dialog>")]
        for control in ('id="input"', 'id="workflow-import-json"', 'id="workflow-io-import"', 'id="workflow-io-close"'):
            self.assertIn(control, dialog)
            self.assertEqual(html.count(control), 1, control)
        self.assertNotIn('class="initial-input"', html)
        menu = html[html.index('id="header-overflow-menu"'):html.index('<dialog id="command-palette"')]
        self.assertIn('id="run-input-open"', menu)
        editor = read("web/editor.js")
        self.assertIn("byId('run-input-open').onclick = () => openWorkflowIo(", editor)
        self.assertIn("openWorkflowIo(`Exported workflow ${state.doc.id}", editor)

    def test_the_legacy_panels_stay_hidden_in_the_node_editor(self):
        css = read("web/n8n-shell.css")
        self.assertIn(".inspector.node-editor-modal > details,\n.inspector.node-editor-modal > .agent-panel { display: none; }", css)

    def test_a_binding_keeps_what_the_form_has_no_field_for(self):
        editor = read("web/editor.js")
        memory = function(editor, "function storeMemory() {")
        self.assertIn("if (!raw && node.memory?.value_path?.length) memory.value_path = node.memory.value_path", memory)
        agent = function(editor, "function storeAgent() {")
        for field in ("prompt_path", "timeout_ms", "allowed_skills"):
            self.assertIn(f"node.agent?.{field}", agent)
        self.assertIn("checkpoint.memory_keys = node.checkpoint.memory_keys", function(editor, "function storeCheckpoint() {"))

    def test_what_is_typed_in_the_node_editor_is_kept(self):
        shell = read("web/n8n-shell.js")
        close = shell[shell.index("function closeEditor() {"):shell.index("function selectedGraphNode()")]
        self.assertLess(close.index("commit?.()"), close.index("inspector.dataset.open = 'false'"))
        self.assertIn("message?.(error.message, true)", close)
        editor = read("web/editor.js")
        # Phase 82 added `runUpTo` after these two.
        self.assertIn("commit: () => storeInspector(),\n  message,\n  runUpTo: action(async nodeId => {", editor)
        self.assertIn("if (!holdInspector) renderInspector()", function(editor, "function draw() {"))
        run = function(editor, "function drawRun(run) {")
        self.assertIn("holdInspector = typingInNodeEditor()", run)
        self.assertIn("try { draw() } finally { holdInspector = false }", run)
        retry_control = editor.index("'node-max-retries', 'node-backoff-ms', 'node-on-error'")
        resilience_handler = editor[retry_control:editor.index("function syncRunLabel()", retry_control)]
        permission_handler = editor[editor.index("byId('node-permission-mode').onchange = action(() => {"):]
        for handler in (resilience_handler, permission_handler):
            self.assertLess(handler.index("storeInspector()"), handler.index("draw()"))
        self.assertIn("try { commit?.() } catch {", read("web/edge-insert.js"))

    def test_errors_and_the_menu_are_in_sight_over_the_node_editor(self):
        css = read("web/n8n-shell.css")
        header = css[css.index(".n8n-header {"):]
        self.assertIn("z-index: 50;", header[:header.index("}")])
        status = css[css.index("\n#status {"):]
        self.assertIn("z-index: 46;", status[:status.index("}")])
        self.assertIn(".inspector.node-editor-modal { padding-bottom: 28px; }", css)

    def test_leaving_unsaved_edits_asks_first(self):
        editor = read("web/editor.js")
        self.assertIn("return documentText(state.doc) !== (state.saved ?? state.opened)", function(editor, "function unsavedEdits() {"))
        opening = function(editor, "async function openWorkflow(id, isCurrent = () => true, workspace) {")
        self.assertLess(opening.index("!leaveDocument()"), opening.index("await readWorkflowApi("))
        self.assertIn("if (!isCurrent()) return", opening)
        self.assertIn("byId('new').onclick = () => { if (leaveDocument()) newDocument() }", editor)
        self.assertIn("window.addEventListener('beforeunload', (event) => {\n  if (unsavedEdits()) event.preventDefault()", editor)
        save = function(editor, "async function save() {")
        self.assertIn("state.saved = sent", save)
        self.assertIn("state.dirty = documentText(state.doc) !== sent", save)

    def test_a_node_put_on_a_connection_can_be_saved(self):
        editor = read("web/editor.js")
        self.assertIn("bumpSchema(Math.max(5, versions[kind] ?? 0))", function(editor, "function bumpForKind(kind) {"))
        self.assertIn("mcp_tool: { connector_id: entry.id },", editor)
        self.assertNotIn("openDrawer(null)\n    }, true)", read("web/n8n-shell.js"))

    def test_a_field_pill_goes_into_the_field_being_edited(self):
        shell = read("web/n8n-shell.js")
        self.assertIn("if (pane?.contains(lastField) && mapper?.canMapField(lastField)) return lastField", shell)
        self.assertIn("inspector?.addEventListener('focusin', (event) => {", shell)
        self.assertIn("if (getMapper?.()?.canMapField(event.target)) lastField = event.target", shell)
        picker = read("web/expression-picker.js")
        self.assertIn("canMapField: field => shown(field) && FIELD_IDS.includes(field.id)", picker)

    def test_requests_use_the_method_and_the_session_the_server_expects(self):
        hub = read("web/integrations-hub.js")
        self.assertIn("/discover`, {})", hub)
        self.assertIn("/refresh`, {})", hub)
        for path in ("web/tables-manager.js", "web/credential-profiles.js", "web/cloudroom-chat.js"):
            source = read(path)
            self.assertNotIn("await fetch(", source, path)
            self.assertNotIn("window.open(`/api/", source, path)
        self.assertIn("if (state.streaming) throw new Error('Wait for this comparison to finish", read("web/model-arena.js"))
        bundle = read("web/workspace-bundle.js")
        run = bundle[bundle.index("async function runImport() {"):]
        self.assertLess(run.index("state.bundle = parseBundle(raw)"), run.index("dry_run: false"))
        self.assertIn("if (state.editing) fillForm(null)", read("web/workflow-tests.js"))
        for path in ("web/node-pinning.js", "web/run-replay.js"):
            self.assertIn("/(^|[^A-Za-z0-9])sk-/.test(encoded)", read(path), path)
        self.assertNotIn("find(node => node.kind === 'trigger')\n    if (selected) fillInspector(selected)", read("web/trigger-runtime.js"))

    def test_the_browser_audit_covers_the_editor_findings(self):
        audit = read("tests/e2e/release_audit.cjs")
        self.assertIn("await editorReview(browser)", audit)
        for name in ("the hover Delete of a node removes that node", "run input and workflow JSON can be reached",
                     "typed fields are kept, an invalid one is reported in sight", "a memory node bound to a path can be left"):
            self.assertIn(name, audit)
        self.assertIn("(Phase 65)", read("CHANGELOG.md"))
        self.assertIn("## Phase 65", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))


if __name__ == "__main__":
    unittest.main()
