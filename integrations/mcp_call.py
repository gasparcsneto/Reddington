"""Invoke one MCP request (`tools/call` or `tools/list`) for workflow `mcp_tool` nodes.

The helper reads a JSON request from stdin and performs the MCP handshake over
streamable HTTP or a stdio child process. Bearer tokens are taken only from the
named environment variable and are never written to stdout or stderr.
"""

import json
import os
import re
import selectors
import shlex
import signal
import subprocess
import sys
import time
import urllib.error
import urllib.request

# The server starts this helper in isolated mode, which leaves its own folder
# off the import path.
sys.path.append(os.path.dirname(os.path.abspath(__file__)))
from net_guard import send_fixed  # noqa: E402
from mcp_stdio_guard import MAX_CONFIG  # noqa: E402

PROTOCOL = "2025-06-18"
MAX_REQUEST = 131_072
MAX_FRAME = 262_144
MAX_RESULT = 65_536
CLIENT = {"name": "reddington", "version": "1"}


class McpError(RuntimeError):
    """The MCP peer broke the bounded protocol contract."""


def reply(payload):
    json.dump(payload, sys.stdout)
    sys.stdout.write("\n")
    return 0


def fail(kind, message):
    return reply({"ok_helper": False, "kind": kind, "error": message[:300]})


def frames(raw, content_type):
    """Return JSON-RPC messages from a JSON or SSE HTTP response body."""
    if "text/event-stream" not in content_type:
        return [strict(raw)] if raw.strip() else []
    messages = []
    data = []
    for line in raw.decode("utf-8", "replace").splitlines() + [""]:
        if line.startswith("data:"):
            data.append(line[5:].lstrip())
        elif not line and data:
            messages.append(strict("\n".join(data)))
            data = []
    return messages


def answer(messages, request_id):
    for message in messages:
        if isinstance(message, dict) and message.get("id") == request_id:
            if "error" in message:
                error = message["error"] if isinstance(message["error"], dict) else {}
                raise McpError(str(error.get("message", "MCP request failed")))
            result = message.get("result")
            if not isinstance(result, dict):
                raise McpError("MCP result must be an object")
            return result
    raise McpError("MCP peer did not answer the request")


class HttpPeer:
    def __init__(self, endpoint, token, deadline):
        self.endpoint = endpoint
        self.token = token
        self.deadline = deadline
        self.session = None

    def post(self, message):
        headers = {
            "Content-Type": "application/json",
            "Accept": "application/json, text/event-stream",
            "MCP-Protocol-Version": PROTOCOL,
        }
        if self.token:
            headers["Authorization"] = f"Bearer {self.token}"
        if self.session:
            headers["Mcp-Session-Id"] = self.session
        remaining = self.deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError("MCP request timed out")
        request = urllib.request.Request(
            self.endpoint, data=json.dumps(message).encode(), headers=headers, method="POST"
        )
        with send_fixed(request, remaining) as response:  # noqa: S310
            session = response.headers.get("Mcp-Session-Id")
            if session and len(session) <= 256:
                self.session = session
            raw = response.read(MAX_FRAME + 1)
            if len(raw) > MAX_FRAME:
                raise McpError("MCP response is too large")
            return frames(raw, response.headers.get("Content-Type", ""))

    def request(self, request_id, method, params):
        message = {"jsonrpc": "2.0", "id": request_id, "method": method, "params": params}
        return answer(self.post(message), request_id)

    def notify(self, method):
        self.post({"jsonrpc": "2.0", "method": method})

    def close(self):
        pass


def not_json(name):
    raise ValueError(f"{name} is not JSON")


def strict(text):
    """JSON as the standard has it: `NaN` and `Infinity` are refused, since they would be written back as invalid JSON."""
    return json.loads(text, parse_constant=not_json)


ENV_REFERENCE = re.compile(r"\{env:([A-Z][A-Z0-9_]{0,63})\}")
ASSIGNMENT = re.compile(r"^[A-Z][A-Z0-9_]{0,63}=")


def from_environment(text):
    """Replaces each `{env:NAME}` with that variable. The error names the variable, never a value."""
    def value(match):
        found = os.environ.get(match.group(1), "")
        if not found:
            raise McpError(f"environment variable {match.group(1)} is not set on the server")
        return found
    return ENV_REFERENCE.sub(value, text)


class StdioPeer:
    def __init__(self, command, env, deadline):
        self.deadline = deadline
        self.closed = False
        self.selector = selectors.DefaultSelector()
        self.process = None
        self.control = None
        self.buffer = b""
        try:
            self._launch(command, env)
            self.selector.register(self.process.stdout, selectors.EVENT_READ)
            os.set_blocking(self.process.stdout.fileno(), False)
            os.set_blocking(self.process.stdin.fileno(), False)
        except (OSError, ValueError, McpError):
            self.close()
            raise

    def _launch(self, command, env):
        # Only this helper holds the control pipe's writer. Its death (even
        # SIGKILL) closes that writer, waking the separate group leader.
        config = json.dumps({"command": command, "env": env}).encode() + b"\n"
        if len(config) > MAX_CONFIG:
            raise McpError("MCP stdio peer configuration is too large")
        control_read, control_write = os.pipe()
        try:
            ready_read, ready_write = os.pipe()
        except OSError:
            os.close(control_read)
            os.close(control_write)
            raise
        try:
            guard = os.path.join(os.path.dirname(os.path.abspath(__file__)), "mcp_stdio_guard.py")
            self.process = subprocess.Popen(  # noqa: S603
                [sys.executable, "-I", "-X", "utf8", guard, str(control_read), str(ready_write)],
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL,
                env={},
                close_fds=True,
                pass_fds=(control_read, ready_write),
                start_new_session=True,
            )
            self.control = control_write
        except (OSError, ValueError):
            os.close(control_write)
            os.close(ready_read)
            raise
        finally:
            os.close(control_read)
            os.close(ready_write)
        try:
            # Send the original env/argv only through the private pipe. The
            # guard's argv and environment never contain connector values.
            os.set_blocking(control_write, False)
            pending = memoryview(config)
            with selectors.DefaultSelector() as writable:
                writable.register(control_write, selectors.EVENT_WRITE)
                while pending:
                    remaining = self.deadline - time.monotonic()
                    if remaining <= 0 or not writable.select(remaining):
                        raise TimeoutError("MCP request timed out")
                    try:
                        written = os.write(control_write, pending)
                    except BlockingIOError:
                        continue
                    if written <= 0:
                        raise OSError("MCP guard did not accept configuration")
                    pending = pending[written:]
            with selectors.DefaultSelector() as readiness:
                readiness.register(ready_read, selectors.EVENT_READ)
                remaining = self.deadline - time.monotonic()
                if remaining <= 0 or not readiness.select(remaining):
                    raise TimeoutError("MCP request timed out")
                if os.read(ready_read, 1) != b"1":
                    raise OSError("MCP peer could not start")
        finally:
            os.close(ready_read)

    def send(self, message):
        # A peer need not read its stdin. A blocking BufferedWriter can
        # outlive our deadline, making the outer Rust timeout kill this
        # helper before it can clean the peer's process group.
        pending = memoryview(json.dumps(message).encode() + b"\n")
        with selectors.DefaultSelector() as writable:
            writable.register(self.process.stdin, selectors.EVENT_WRITE)
            while pending:
                remaining = self.deadline - time.monotonic()
                if remaining <= 0 or not writable.select(remaining):
                    raise TimeoutError("MCP request timed out")
                try:
                    written = os.write(self.process.stdin.fileno(), pending)
                except BlockingIOError:
                    continue
                if written <= 0:
                    raise McpError("MCP stdio peer did not accept the request")
                pending = pending[written:]

    def read(self):
        while b"\n" not in self.buffer:
            remaining = self.deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError("MCP request timed out")
            if not self.selector.select(remaining):
                raise TimeoutError("MCP request timed out")
            chunk = os.read(self.process.stdout.fileno(), 65_536)
            if not chunk:
                raise McpError("MCP stdio peer closed its output")
            self.buffer += chunk
            if len(self.buffer) > MAX_FRAME:
                raise McpError("MCP response is too large")
        line, self.buffer = self.buffer.split(b"\n", 1)
        return strict(line) if line.strip() else None

    def request(self, request_id, method, params):
        self.send({"jsonrpc": "2.0", "id": request_id, "method": method, "params": params})
        for _ in range(256):
            message = self.read()
            if isinstance(message, dict) and message.get("id") == request_id and "method" not in message:
                return answer([message], request_id)
        raise McpError("MCP peer did not answer the request")

    def notify(self, method):
        self.send({"jsonrpc": "2.0", "method": method})

    def _signal_group(self, signum):
        try:
            os.killpg(self.process.pid, signum)
        except OSError:
            pass

    def _wait_without_reaping(self):
        """Give the leader a bounded grace, keeping its PID reserved.

        Reaping before the last group signal both misses a TERM-resistant
        descendant and can allow the group ID to be reused. On platforms
        without waitid/WNOWAIT, use the bounded grace without polling.
        """
        deadline = time.monotonic() + 1
        if not all(hasattr(os, name) for name in ("waitid", "P_PID", "WEXITED", "WNOHANG", "WNOWAIT")):
            time.sleep(1)
            return True
        while True:
            try:
                if os.waitid(os.P_PID, self.process.pid, os.WEXITED | os.WNOHANG | os.WNOWAIT):
                    return True
            except ChildProcessError:
                # Something else already reaped the leader. Do not signal a
                # group ID that we can no longer prove is still reserved.
                return False
            except OSError:
                time.sleep(max(0, deadline - time.monotonic()))
                return True
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                return True
            time.sleep(min(0.02, remaining))

    def close(self):
        if self.closed:
            return
        self.closed = True
        # The group may have children that ignored TERM even when the leader
        # exited promptly. Send the final KILL before reaping the leader.
        if self.process is not None and self.process.returncode is None:
            self._signal_group(signal.SIGTERM)
            if self._wait_without_reaping():
                self._signal_group(signal.SIGKILL)
            try:
                self.process.wait(timeout=1)
            except subprocess.TimeoutExpired:
                pass
        if self.control is not None:
            os.close(self.control)
            self.control = None
        self.selector.close()
        if self.process is not None:
            for stream in (self.process.stdin, self.process.stdout):
                try:
                    stream.close()
                except OSError:
                    pass


def bounded(result):
    encoded = json.dumps(result)
    if len(encoded) > MAX_RESULT:
        raise McpError("MCP result is too large")
    return result


def main():
    raw = sys.stdin.buffer.read(MAX_REQUEST + 1)
    if len(raw) > MAX_REQUEST:
        return fail("invalid", "request too large")
    try:
        request = json.loads(raw)
    except ValueError:
        return fail("invalid", "invalid request")
    transport = request.get("transport")
    method = request.get("method")
    if method not in {"tools/call", "tools/list"}:
        return fail("invalid", "unsupported MCP method")
    timeout_ms = request.get("timeout_ms")
    if not isinstance(timeout_ms, int) or not 100 <= timeout_ms <= 120_000:
        return fail("invalid", "invalid timeout")
    deadline = time.monotonic() + timeout_ms / 1000
    env_name = request.get("api_key_env")
    token = os.environ.get(env_name, "") if isinstance(env_name, str) and env_name else ""
    if env_name and not token:
        return fail("invalid", "MCP connector secret is not configured")
    started = time.monotonic()
    peer = None
    try:
        if transport == "http":
            peer = HttpPeer(str(request.get("endpoint", "")), token, deadline)
        elif transport == "stdio":
            command = shlex.split(str(request.get("command", "")))
            env = {"PATH": os.environ.get("PATH", "/usr/bin:/bin"), "HOME": os.environ.get("HOME", "/tmp")}
            if token:
                env[env_name] = token
            # A server that needs more than one variable, or a secret as an
            # argument, names them: leading `NAME=value` words are its
            # environment, and `{env:NAME}` anywhere stands for that variable
            # of this server, read now and stored nowhere.
            while command and ASSIGNMENT.match(command[0]):
                name, value = command.pop(0).split("=", 1)
                env[name] = from_environment(value)
            command = [from_environment(word) for word in command]
            if not command:
                return fail("invalid", "empty MCP stdio command")
            peer = StdioPeer(command, env, deadline)
        else:
            return fail("invalid", "unsupported MCP transport")
        initialized = peer.request(
            1, "initialize", {"protocolVersion": PROTOCOL, "capabilities": {}, "clientInfo": CLIENT}
        )
        peer.notify("notifications/initialized")
        if method == "tools/list":
            result = peer.request(2, "tools/list", {})
            tools = result.get("tools")
            if not isinstance(tools, list):
                raise McpError("MCP tools/list returned no tools")
            result = {"tools": tools[:128]}
        else:
            arguments = request.get("arguments")
            result = peer.request(
                2, "tools/call", {"name": request.get("tool"), "arguments": arguments if isinstance(arguments, dict) else {}}
            )
        server = initialized.get("serverInfo") if isinstance(initialized.get("serverInfo"), dict) else {}
        return reply({
            "ok_helper": True,
            "result": bounded(result),
            "server": {"name": str(server.get("name", ""))[:120], "version": str(server.get("version", ""))[:60]},
            "duration_ms": int((time.monotonic() - started) * 1000),
        })
    except (TimeoutError, subprocess.TimeoutExpired):
        return fail("timeout", "MCP request timed out")
    except urllib.error.HTTPError as error:
        return fail("transport", f"MCP endpoint answered HTTP {error.code}")
    except (urllib.error.URLError, OSError) as error:
        if isinstance(getattr(error, "reason", None), TimeoutError):
            return fail("timeout", "MCP request timed out")
        return fail("transport", "MCP peer is unreachable")
    except McpError as error:
        return fail("protocol", str(error))
    except ValueError:
        return fail("protocol", "MCP peer sent invalid JSON")
    finally:
        if peer is not None:
            peer.close()


if __name__ == "__main__":
    sys.exit(main())
