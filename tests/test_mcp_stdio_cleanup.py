"""Normal stdio MCP helper teardown kills same-group descendants before reaping."""
import json
import os
import shlex
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "tests/fixtures/mcp_stdio_group.py"


def pids(marker):
    return [tuple(map(int, identity.split(":"))) for identity in marker.read_text().split()] if marker.exists() else []


def alive(identity):
    pid, start = identity
    try:
        fields = Path(f"/proc/{pid}/stat").read_text().rsplit(") ", 1)[1].split()
        return int(fields[19]) == start and fields[0] != "Z"
    except FileNotFoundError:
        return False


def assert_ended(marker):
    recorded = pids(marker)
    assert recorded, "fixture never started"
    deadline = time.monotonic() + 2
    while time.monotonic() < deadline and any(alive(pid) for pid in recorded):
        time.sleep(.02)
    assert not any(alive(pid) for pid in recorded), ("MCP process still executing", recorded)


def cleanup(marker):
    for identity in pids(marker):
        if alive(identity):
            try:
                os.kill(identity[0], signal.SIGKILL)
            except ProcessLookupError:
                pass


@unittest.skipUnless(sys.platform.startswith("linux"), "uses Linux process state")
class StdioGroupCleanupTests(unittest.TestCase):
    def test_success_and_timeout_clean_the_group(self):
        for mode, expected in (("prompt", True), ("stubborn", True), ("timeout", False)):
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as tmp:
                marker = Path(tmp) / "pids"
                command = shlex.join([sys.executable, "-I", str(FIXTURE), str(marker), mode])
                payload = {"transport": "stdio", "command": command, "method": "tools/call",
                           "tool": "report", "arguments": {}, "timeout_ms": 500}
                try:
                    result = subprocess.run(
                        [sys.executable, "-I", str(ROOT / "integrations/mcp_call.py")],
                        input=json.dumps(payload), text=True, capture_output=True, timeout=8,
                        check=True,
                    )
                    reply = json.loads(result.stdout)
                    self.assertEqual(reply["ok_helper"], expected, reply)
                    if not expected:
                        self.assertEqual(reply["kind"], "timeout", reply)
                    assert_ended(marker)
                finally:
                    cleanup(marker)

    def test_unread_pipe_respects_the_helper_deadline(self):
        with tempfile.TemporaryDirectory() as tmp:
            marker = Path(tmp) / "pids"
            command = shlex.join([sys.executable, "-I", str(FIXTURE), str(marker), "unread"])
            payload = {"transport": "stdio", "command": command, "method": "tools/call",
                       "tool": "report", "arguments": {"value": "x" * 30000}, "timeout_ms": 300}
            try:
                # The fixture shrinks its input pipe to 4 KiB and never
                # reads after initialize; this must be our own timeout,
                # not subprocess.run's outer safety timeout.
                result = subprocess.run(
                    [sys.executable, "-I", str(ROOT / "integrations/mcp_call.py")],
                    input=json.dumps(payload), text=True, capture_output=True, timeout=3,
                    check=True,
                )
                reply = json.loads(result.stdout)
                self.assertFalse(reply["ok_helper"], reply)
                self.assertEqual(reply["kind"], "timeout", reply)
                assert_ended(marker)
            finally:
                cleanup(marker)


if __name__ == "__main__":
    unittest.main()
