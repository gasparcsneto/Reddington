"""Run the text-only Hermes client and relay inside its private capsule."""

import argparse
import contextlib
import json
from pathlib import Path
import socket
import sys
from threading import Event, Lock, Thread
from time import monotonic

from integrations.acp import Client, PEER_HOME
from integrations.acp_relay import loopback_relay
from integrations.stdio import ProtocolError, parse_json

MAX_INPUT = 4096
MAX_OUTPUT = 65_536
MAX_INPUT_RECORD = 6 * MAX_INPUT + 128
MAX_TEXT_EVENT = 16_384


class CancelClient(Client):
    def __init__(self, *args, **kwargs):
        self.send_lock = Lock()
        super().__init__(*args, **kwargs)

    def send(self, payload, deadline):
        with self.send_lock:
            super().send(payload, deadline)


def event(**value):
    data = json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode()
    if len(data) > MAX_TEXT_EVENT:
        raise ProtocolError("capsule event limit")
    sys.stdout.buffer.write(data + b"\n")
    sys.stdout.buffer.flush()


def configure(home, port, model, capacity):
    # JSON is a subset of the YAML read by Hermes. No user config is mounted.
    (home / "config.yaml").write_text(json.dumps({
        "model": {"provider": "lmstudio", "default": model, "context_length": capacity,
                  "base_url": f"http://127.0.0.1:{port}/v1"},
        # The ACP frontend's gateway resolves the CLI toolsets. In Hermes an
        # explicit empty list denies all tools, including default MCP servers.
        "platform_toolsets": {"acp": [], "cli": [], "local": [], "tui": []}, "mcp_servers": {},
        "agent": {"reasoning_effort": "none", "max_turns": 1, "coding_context": "off"},
        "display": {"streaming": True}, "auxiliary": {"title_generation": {"enabled": False}},
    }))


def prompt(client, home, text):
    stopping = Event()
    signal = home / "cancel"
    total = 0

    def watch():
        while not stopping.wait(.025):
            if signal.is_file():
                client.cancel()
                return

    def observe(update):
        nonlocal total
        if update["type"] != "text":
            client.cancel()
            raise ProtocolError("capsule event denied")
        body = update["text"]
        total += len(body.encode("utf-8"))
        if total > MAX_OUTPUT:
            raise ProtocolError("capsule output limit")
        event(type="text", text=body)

    thread = Thread(target=watch, daemon=True)
    thread.start()
    try:
        result = client.prompt(text, observe)
        event(type="finished", reason=result["reason"])
    finally:
        stopping.set()
        thread.join(.3)


def run(front, hermes, venv, model, capacity):
    if [name for _, name in socket.if_nameindex()] != ["lo"] or not front.is_socket():
        raise ProtocolError("capsule isolation unverified")
    home = Path(PEER_HOME)
    # The pinned ACP frontend uses this upstream switch to auto-start a
    # sessions-only owner inside the same capsule and delegated attempt.
    command = ["/usr/bin/env", f"HOME={home}", f"PYTHONPATH={hermes}",
               "HERMES_SINGLE_QUERY_SESSION=1", str(venv / "bin/python"), "-P", "-m", "acp_adapter.entry"]
    with loopback_relay(front, monotonic() + 45) as port:
        configure(home, port, model, capacity)
        with contextlib.closing(CancelClient(command, home, home, 35, peer_workdir=PEER_HOME)) as client:
            client.initialize()
            client.open_session()
            event(type="ready")
            record = sys.stdin.buffer.readline(MAX_INPUT_RECORD + 1)
            if len(record) > MAX_INPUT_RECORD or not record.endswith(b"\n"):
                raise ProtocolError("capsule input limit")
            value = parse_json(record)
            if (not isinstance(value, dict) or value.keys() != {"input"}
                    or not isinstance(value["input"], str) or not value["input"].strip()
                    or len(value["input"].encode("utf-8")) > MAX_INPUT):
                raise ProtocolError("invalid capsule prompt")
            prompt(client, home, value["input"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("front", type=Path)
    parser.add_argument("hermes", type=Path)
    parser.add_argument("venv", type=Path)
    parser.add_argument("model")
    parser.add_argument("capacity", type=int)
    args = parser.parse_args()
    try:
        run(args.front, args.hermes, args.venv, args.model, args.capacity)
    except (OSError, ValueError, ProtocolError):
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
