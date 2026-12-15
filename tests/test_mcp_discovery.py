import json
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
import unittest

from integrations.mcp import CatalogClient, PROTOCOL, load_manifest, runtime_files, schema_sha256
from integrations.stdio import ProtocolError
from mcp_catalog_peer import DATA


class McpDiscoveryTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.home = Path(directory.name)
        self.sha = schema_sha256(DATA)
        self.allowed = {"text.preview": self.sha}

    def client(self, mode):
        peer = Path(__file__).with_name("mcp_catalog_peer.py").resolve()
        client = CatalogClient([sys.executable, str(peer), mode], self.home, self.home, 2)
        self.addCleanup(client.close)
        return client

    def test_catalog_pagination_and_explicit_scope(self):
        catalog, denied = self.client("valid").discover(self.allowed)
        self.assertEqual(catalog, [
            {"name": "text.preview", "schema_sha256": self.sha, "permission": "catalog"},
        ])
        self.assertEqual(denied, 2)

    def test_rejects_identity_drift_capabilities_and_malformed_pagination(self):
        for mode, error in (
            ("version", "negotiate"), ("capability", "negotiate"),
            ("schema", "schema differs"), ("request", "outside the client policy"),
            ("duplicate", "repeated MCP tool"), ("cycle", "repeated MCP catalog cursor"),
        ):
            with self.subTest(mode=mode), self.assertRaisesRegex(ProtocolError, error):
                self.client(mode).discover(self.allowed)

    def test_manifest_deny_by_default_and_limit_mounts(self):
        manifest = self.home / "manifest.json"
        manifest.write_text(json.dumps({
            "version": 1, "protocol": PROTOCOL, "peer": "local-parser",
            "tools": [{"name": name, "schema_sha256": self.sha}
                      for name in ("text.preview", "text.hidden")],
        }))
        self.assertEqual(load_manifest(manifest, ["text.preview"]), ("local-parser", self.allowed))
        for selection in ([], ["not.in.manifest"], ["text.preview", "text.preview"]):
            with self.subTest(selection=selection), self.assertRaisesRegex(ProtocolError, "explicitly allowed"):
                load_manifest(manifest, selection)
        manifest.write_text('{"version":1,"version":2}')
        with self.assertRaisesRegex(ProtocolError, "invalid JSON"):
            load_manifest(manifest, ["text.preview"])
        with self.assertRaisesRegex(ProtocolError, "regular files"):
            runtime_files([self.home])
        self.assertEqual(runtime_files([manifest]), [manifest])


if __name__ == "__main__":
    unittest.main()
