import json
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
import unittest

if __name__ != "__main__":
    from integrations.acp import Client, ProtocolError
    from integrations.models import AcpProvider, ModelRouter


def peer():
    def read():
        return json.loads(sys.stdin.readline())

    def send(message):
        print(json.dumps({"jsonrpc": "2.0", **message}), flush=True)

    def update(kind, **fields):
        send({"method": "session/update", "params": {
            "sessionId": "controlled-session",
            "update": {"sessionUpdate": kind, **fields},
        }})

    for line in sys.stdin:
        request = json.loads(line)
        method = request["method"]
        args = request["params"]
        if method == "initialize":
            assert args["clientCapabilities"] == {}
            result = {"protocolVersion": 1, "agentCapabilities": {"loadSession": True}}
        elif method == "session/new":
            assert args["mcpServers"] == []
            result = {"sessionId": "controlled-session"}
        elif method == "session/load":
            assert args["sessionId"] == "controlled-session"
            result = {}
        elif method == "session/prompt":
            command = args["prompt"][0]["text"]
            if command == "exit":
                sys.exit(7)
            if command == "timeout":
                assert read()["method"] == "session/cancel"
                continue
            update("agent_message_chunk", content={"type": "text", "text": "hello"})
            if command == "cancel":
                cancel = read()
                assert cancel["method"] == "session/cancel"
                assert "id" not in cancel
                result = {"stopReason": "cancelled"}
            else:
                update("tool_call", title="private arguments")
                send({"id": 100, "method": "session/request_permission", "params": {}})
                assert read()["result"]["outcome"]["outcome"] == "cancelled"
                send({"id": 101, "method": "fs/read_text_file", "params": {}})
                assert read()["error"]["code"] == -32601
                result = {"stopReason": "end_turn", "usage": {"inputTokens": 3, "outputTokens": 2}}
        else:
            raise AssertionError(method)
        send({"id": request["id"], "result": result})


class AcpTests(unittest.TestCase):
    def connect(self, session=None):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        client = Client(
            [sys.executable, str(Path(__file__).resolve()), "peer"],
            directory.name, directory.name, timeout=3,
        )
        self.addCleanup(client.close)
        self.assertEqual(client.initialize(), {"protocol_version": 1, "load_session": True})
        self.assertEqual(client.open_session(session), "controlled-session")
        return client

    def test_stream_denies_tools_and_file_access_and_reports_provider_usage(self):
        provider = AcpProvider(self.connect())
        router = ModelRouter({"operator-acp": provider}, {"research": "operator-acp"})
        self.assertTrue(router.select("research").capabilities.streaming)
        with self.assertRaisesRegex(ValueError, "no configured model route"):
            router.select("other")
        with self.assertRaisesRegex(ValueError, "unconfigured"):
            ModelRouter({}, {"research": "missing"})
        events = []
        result = router.select("research").prompt("hello", events.append)
        self.assertEqual(events, [
            {"type": "text", "text": "hello"},
            {"type": "tool_call"},
            {"type": "permission_denied"},
        ])
        self.assertEqual(result["usage"], {"inputTokens": 3, "outputTokens": 2})

    def test_recovery_negotiation_and_cooperative_cancellation(self):
        client = self.connect("controlled-session")
        self.assertEqual(client.prompt("cancel", lambda _: client.cancel()), {
            "type": "finished", "reason": "cancelled", "usage": None,
        })

    def test_deadline_and_failed_peer(self):
        client = self.connect()
        client.timeout = 0.2
        with self.assertRaises(TimeoutError):
            client.prompt("timeout", self.fail)
        client.close()
        self.assertIsNotNone(client.child.returncode)
        with self.assertRaisesRegex(ProtocolError, "exited"):
            self.connect().prompt("exit", self.fail)


if __name__ == "__main__" and sys.argv[1:] == ["peer"]:
    peer()
