"""Bounded JSON-RPC framing and local process supervision for stdio peers."""

import contextlib
import json
import os
from pathlib import Path
import resource
import selectors
import signal
import subprocess
import sys
import time

FRAME_BYTES = 65_536
MAX_EVENTS = 128
PEER_HOME = "/home/acp"


class ProtocolError(RuntimeError):
    """A peer failed its bounded protocol contract."""


def _limited_exec(command):
    for limit, amount in (
        (resource.RLIMIT_CPU, 60),
        (resource.RLIMIT_AS, 1_610_612_736),
        (resource.RLIMIT_FSIZE, 33_554_432),
        (resource.RLIMIT_NOFILE, 64),
        (resource.RLIMIT_CORE, 0),
    ):
        resource.setrlimit(limit, (amount, amount))
    os.execv(command[0], command)


def sandbox_command(command, profile, runtimes):
    """Deny host networking and expose only system runtime and operator inputs."""
    launcher = Path("/usr/bin/bwrap")
    if not launcher.is_file():
        raise ProtocolError("stdio peer requires Bubblewrap with user and network namespaces")
    mounts = [
        str(launcher), "--unshare-all", "--die-with-parent", "--new-session",
        "--cap-drop", "ALL", "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp",
    ]
    for system in ("/usr", "/lib", "/lib64", "/bin"):
        if Path(system).exists():
            mounts.extend(("--ro-bind", system, system))
    for path in runtimes:
        source = path.resolve(strict=True)
        if source == Path("/") or not path.is_absolute():
            raise ProtocolError("runtime mounts must be explicit absolute paths below root")
        mounts.extend(("--ro-bind", str(source), str(path)))
    home = profile.resolve(strict=True)
    if home == Path("/") or not home.is_dir():
        raise ProtocolError("peer profile must be a dedicated directory")
    return [
        *mounts, "--bind", str(home), PEER_HOME, "--chdir", PEER_HOME,
        "--clearenv", "--setenv", "HOME", PEER_HOME, "--setenv", "HERMES_HOME", PEER_HOME,
        "--setenv", "PATH", "/usr/bin:/bin", "--", *command,
    ]


def _unique_keys(fields):
    result = {}
    for key, value in fields:
        if key in result:
            raise ValueError("repeated key")
        result[key] = value
    return result


def _nonfinite(_):
    raise ValueError("nonfinite number")


def parse_json(value):
    try:
        if isinstance(value, (bytes, bytearray)):
            value = value.decode("utf-8")
        return json.loads(value, object_pairs_hook=_unique_keys, parse_constant=_nonfinite)
    except (ValueError, RecursionError) as error:
        raise ProtocolError("invalid JSON from stdio peer or manifest") from error


class StdioPeer:
    def __init__(self, command, workdir, profile, timeout=10):
        self.timeout = timeout
        self.child = subprocess.Popen(
            [sys.executable, str(Path(__file__).resolve()), *command],
            cwd=Path(workdir).resolve(),
            env={"PATH": "/usr/local/bin:/usr/bin:/bin", "HERMES_HOME": str(profile)},
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            start_new_session=True,
        )
        os.set_blocking(self.child.stdout.fileno(), False)
        os.set_blocking(self.child.stdin.fileno(), False)
        self.buffer = bytearray()
        self.sequence = 0

    def close(self):
        self.child.stdin.close()
        if self.child.poll() is None:
            try:
                self.child.wait(timeout=.15)
            except subprocess.TimeoutExpired:
                with contextlib.suppress(ProcessLookupError):
                    os.killpg(self.child.pid, signal.SIGTERM)
                try:
                    self.child.wait(timeout=.3)
                except subprocess.TimeoutExpired:
                    with contextlib.suppress(ProcessLookupError):
                        os.killpg(self.child.pid, signal.SIGKILL)
                    self.child.wait(timeout=2)
        self.child.stdout.close()

    def wait_fd(self, stream, event, deadline):
        remaining = deadline - time.monotonic()
        with selectors.DefaultSelector() as selector:
            selector.register(stream, event)
            if remaining <= 0 or not selector.select(remaining):
                raise TimeoutError("stdio peer deadline exceeded")

    def send(self, payload, deadline):
        data = json.dumps(payload, separators=(",", ":"), allow_nan=False).encode() + b"\n"
        if len(data) > FRAME_BYTES:
            raise ProtocolError("stdio peer request exceeds frame limit")
        while data:
            self.wait_fd(self.child.stdin, selectors.EVENT_WRITE, deadline)
            try:
                data = data[os.write(self.child.stdin.fileno(), data):]
            except BlockingIOError:
                continue
            except BrokenPipeError as error:
                raise ProtocolError("stdio peer closed its input") from error

    def receive(self, deadline):
        while b"\n" not in self.buffer:
            self.wait_fd(self.child.stdout, selectors.EVENT_READ, deadline)
            try:
                data = os.read(self.child.stdout.fileno(), 4096)
            except BlockingIOError:
                continue
            if not data:
                raise ProtocolError("stdio process exited before replying")
            self.buffer.extend(data)
            if len(self.buffer) > FRAME_BYTES and b"\n" not in self.buffer[:FRAME_BYTES]:
                raise ProtocolError("stdio peer response exceeds frame limit")
        line, _, self.buffer = self.buffer.partition(b"\n")
        if len(line) >= FRAME_BYTES:
            raise ProtocolError("stdio peer response exceeds frame limit")
        message = parse_json(line)
        if not isinstance(message, dict) or message.get("jsonrpc") != "2.0":
            raise ProtocolError("stdio peer sent an invalid frame")
        return message

    def call(self, method, params, observer=lambda _: None, *, deadline=None):
        self.sequence += 1
        identifier = self.sequence
        deadline = deadline if deadline is not None else time.monotonic() + self.timeout
        self.send({"jsonrpc": "2.0", "id": identifier, "method": method, "params": params}, deadline)
        for _ in range(MAX_EVENTS):
            if time.monotonic() >= deadline:
                raise TimeoutError("stdio peer deadline exceeded")
            response = self.receive(deadline)
            if "method" in response:
                if not isinstance(response["method"], str):
                    raise ProtocolError("stdio peer sent an invalid method")
                self.peer_message(response, observer, deadline)
                continue
            if type(response.get("id")) is not int or response["id"] != identifier:
                raise ProtocolError("stdio response ID does not match request")
            if "error" in response:
                raise ProtocolError(f"stdio peer rejected {method}")
            result = response.get("result")
            if not isinstance(result, dict):
                raise ProtocolError("stdio response did not provide a result object")
            return result
        raise ProtocolError("stdio peer event limit exceeded")

    def peer_message(self, message, observer, deadline):
        raise ProtocolError("unexpected request or notification from stdio peer")


if __name__ == "__main__":
    _limited_exec(sys.argv[1:])
