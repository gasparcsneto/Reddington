"""Contract checks for workspace files and schema-22 media nodes."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseTwentyFiveContractTests(unittest.TestCase):
    def test_studio_exposes_media_files_and_attachments(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('id="add-media-node"', html)
        self.assertIn('data-kind="media"', html)
        self.assertIn('id="media-fields"', html)
        self.assertIn('id="media-test-extract"', html)
        self.assertIn("Test Extract", html)
        self.assertIn('id="chat-attach"', html)
        self.assertIn("Attach File", html)
        self.assertNotIn("sk-", html)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("Insert Media Node", editor)
        self.assertIn("Open Workspace Files", editor)
        self.assertIn("media-studio.js", editor)
        self.assertIn("workspace-files.js", editor)
        palette = (ROOT / "web" / "command-palette.js").read_text()
        self.assertIn("Media / File", palette)
        explorer = (ROOT / "web" / "visual-explorer.js").read_text()
        self.assertIn("Files", explorer)
        server = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("/media-studio.js", server)
        self.assertIn("/workspace-files.js", server)
        self.assertIn("/api/files/upload", (ROOT / "src" / "workspace_files_api.rs").read_text())
        self.assertIn("/api/nodes/media/test", (ROOT / "src" / "workflow_media_api.rs").read_text())
        files = (ROOT / "src" / "workspace_files.rs").read_text()
        self.assertIn("workspace_files", files)
        self.assertIn("path traversal", files)
        media = (ROOT / "src" / "workflow_media.rs").read_text()
        self.assertIn("document-vision-triage-pipeline", media)
        self.assertIn("vision_payload", media)
        runner = (ROOT / "web" / "app-runner.js").read_text()
        self.assertIn("attachments", runner)
        # Published chat brings files with the invocation; it no longer uses
        # the administrative vault endpoint or sends caller-owned IDs.
        self.assertIn("/with-files", runner)
        self.assertIn("new FormData()", runner)
        self.assertNotIn("/api/files/upload", runner)
        self.assertIn('"/api/run/{slug}/with-files"', (ROOT / "src" / "published_apps_api.rs").read_text())

    def test_guide_documents_media_files_and_attachments(self):
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("Insert Media Node", guide)
        self.assertIn("schema 22", guide.lower())
        self.assertIn("Document & Vision Triage Pipeline", guide)
        self.assertIn("Test Extract", guide)
        self.assertIn("/api/files/upload", guide)
        self.assertIn("Open Workspace Files", guide)
        self.assertIn("arquivo", guide)
        self.assertIn("attachments", guide)


if __name__ == "__main__":
    unittest.main()
