import json
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from integrations.mcp import CatalogClient, schema_sha256
from integrations.mcp_pure import call_preview, read_arguments
from integrations.mcp_pure_contract import DESCRIPTOR, TOOL
from integrations.stdio import ProtocolError

TESTS = Path(__file__).resolve().parent
PEER = TESTS.parent / "integrations/mcp_pure_peer.py"
FAULT = TESTS / "mcp_pure_fault_peer.py"


class McpPureCallTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.home = Path(directory.name)
        self.arguments = {"text": "áβ💡ok", "limit": 3}

    def client(self, peer, *arguments, timeout=2):
        client = CatalogClient([sys.executable, str(peer), *arguments], self.home, self.home, timeout)
        self.addCleanup(client.close)
        return client

    def test_bundled_peer_has_one_explicit_call_under_one_deadline(self):
        client = self.client(PEER)
        with patch.object(client, "call", wraps=client.call) as traced:
            result = call_preview(client, TOOL, self.arguments)
        self.assertEqual(result["result"], {"preview": "áβ💡", "truncated": True})
        self.assertEqual(result["schema_sha256"], schema_sha256(DESCRIPTOR))
        self.assertEqual([entry.args[0] for entry in traced.call_args_list],
                         ["initialize", "tools/list", "tools/call"])
        self.assertEqual(len({entry.kwargs["deadline"] for entry in traced.call_args_list}), 1)

    def test_rejects_unapproved_selection_and_invalid_arguments_before_rpc(self):
        client = self.client(PEER)
        with patch.object(client, "call", wraps=client.call) as traced:
            with self.assertRaisesRegex(ValueError, "select"):
                call_preview(client, "other.tool", self.arguments)
            for arguments in (
                {"text": "", "limit": 3}, {"text": "a", "limit": True}, {"text": "a", "limit": 81},
                {"text": "a"}, {"text": "a", "limit": 3, "url": "ignored"}, {"text": "\ud800", "limit": 3},
            ):
                with self.subTest(arguments=arguments), self.assertRaisesRegex(ValueError, "arguments"):
                    call_preview(client, TOOL, arguments)
            traced.assert_not_called()

    def test_rejects_schema_drift_before_call_and_drops_untrusted_content(self):
        client = self.client(FAULT, "drift")
        with patch.object(client, "call", wraps=client.call) as traced:
            with self.assertRaisesRegex(ProtocolError, "schema differs"):
                call_preview(client, TOOL, self.arguments)
        self.assertEqual([entry.args[0] for entry in traced.call_args_list], ["initialize", "tools/list"])
        result = call_preview(self.client(FAULT, "metadata"), TOOL, {"text": "okay", "limit": 2})
        self.assertEqual(result["result"], {"preview": "ok", "truncated": True})
        self.assertNotIn("peer metadata", json.dumps(result))

    def test_rejects_error_and_malformed_result_and_does_not_retry_timeout(self):
        with self.assertRaisesRegex(ProtocolError, "rejected the call"):
            call_preview(self.client(FAULT, "error"), TOOL, self.arguments)
        with self.assertRaisesRegex(ValueError, "invalid result"):
            call_preview(self.client(FAULT, "invalid"), TOOL, self.arguments)
        client = self.client(FAULT, "stall", timeout=1.5)
        with patch.object(client, "call", wraps=client.call) as traced:
            with self.assertRaises(TimeoutError):
                call_preview(client, TOOL, self.arguments)
        self.assertEqual([e.args[0] for e in traced.call_args_list].count("tools/call"), 1)

    def test_argument_file_has_size_and_json_bounds(self):
        arguments = self.home / "args.json"
        arguments.write_text('{"text":"ok","limit":2,"limit":3}')
        with self.assertRaisesRegex(ProtocolError, "invalid JSON"):
            read_arguments(arguments)
        arguments.write_text(" " * 16_385)
        with self.assertRaisesRegex(ValueError, "file limit"):
            read_arguments(arguments)


if __name__ == "__main__":
    unittest.main()
