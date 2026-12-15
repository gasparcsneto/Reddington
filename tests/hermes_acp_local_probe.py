"""Opt-in Hermes ACP experiment with pinned local inputs and private loopback."""

import argparse
from contextlib import closing
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tarfile
from tempfile import TemporaryDirectory

from llama_fixture import PIN, pinned_model, port, sha256, wait_ready

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from integrations.acp import Client, PEER_HOME, ProtocolError, sandbox_command
from integrations.models import AcpProvider

HERMES_SHA = "0d1146454c1f98757ec420f14ab480c29dc8367e"
HERMES_ARCHIVE_SHA = "af15062fb9c3293e88c627da76b5e621ded98c222b14d462450c0246f9f1eb13"
MODEL = "reddington-acp-fixture"
CONTEXT = 4096
OUTPUT = 96
PROMPT = "What is 2 + 2? Answer in one short sentence."
CANCEL_PROMPT = "List 40 kinds of fruit. Use a separate sentence for each."


def requests(log):
    """Read only bounded shape data from synthetic llama.cpp verbose logs."""
    result = []
    upcoming = False
    for line in log.read_text().splitlines():
        if "log_server_r: done request:" in line:
            upcoming = "POST /v1/chat/completions" in line
        elif upcoming and "log_server_r: request:  " in line:
            payload = json.loads(line.split("log_server_r: request:  ", 1)[1])
            result.append({
                "model": payload["model"],
                "stream": payload.get("stream") is True,
                "tool_count": len(payload.get("tools", [])),
            })
            upcoming = False
    return result


def observe_turn(provider, prompt, cancel=False):
    chunks = []
    cancelled = False

    def observe(event):
        nonlocal cancelled
        assert event["type"] == "text", "unexpected ACP tool or permission event"
        if not event["text"]:
            return
        chunks.append(event["text"])
        if cancel and not cancelled:
            provider.cancel()
            cancelled = True

    result = provider.prompt(prompt, observe)
    return {"stop_reason": result["reason"], "chunks": len(chunks),
            "usage_reported_by_acp": result["usage"],
            "cancel_sent_after_text": cancelled, "text": "".join(chunks)}


def configure(home, peer, provider):
    (home / "config.yaml").write_text(json.dumps({
        "model": {"provider": provider, "default": MODEL, "context_length": CONTEXT,
                  "base_url": f"http://127.0.0.1:{peer}/v1"},
        "platform_toolsets": {"acp": [], "local": []},
        "mcp_servers": {},
        "agent": {"reasoning_effort": "none", "max_turns": 1},
        "display": {"streaming": True},
        "auxiliary": {"title_generation": {"enabled": False}},
    }))


def exercise(mode, hermes, venv, program, weights):
    interfaces = [name for _, name in socket.if_nameindex()]
    assert interfaces == ["lo"] and Path.home() == Path(PEER_HOME)
    home = Path(PEER_HOME)
    log = home / "llama.log"
    peer = port()
    configure(home, peer, mode)
    command = ["/usr/bin/env", f"HOME={PEER_HOME}", f"PYTHONPATH={hermes}",
               str(venv / "bin/python"), "-P", "-m", "acp_adapter.entry"]
    model = [str(program), "--host", "127.0.0.1", "--port", str(peer), "-m", str(weights),
             "--alias", MODEL, "-c", str(CONTEXT), "-n", str(OUTPUT), "-t", "1", "-ngl", "0",
             "--parallel", "1", "--temp", "0", "--no-context-shift", "--log-verbose"]
    with log.open("wb") as handle, subprocess.Popen(model, stdout=handle, stderr=handle) as process:
        try:
            wait_ready(process, peer)
            with closing(Client(command, home, home, 35, peer_workdir=PEER_HOME)) as client:
                capabilities = client.initialize()
                assert capabilities == {"protocol_version": 1, "load_session": True}
                client.open_session()
                provider = AcpProvider(client)
                if mode == "custom":
                    try:
                        observe_turn(provider, PROMPT)
                    except ProtocolError as error:
                        assert str(error) == "stdio peer rejected session/prompt"
                    else:
                        raise AssertionError("custom provider did not reject the small context")
                    diagnostic = (home / "logs/gateway.log").read_text()
                    assert "below the minimum 64,000 required by Hermes Agent" in diagnostic
                    completion = {"status": "rejected_before_generation", "minimum_context": 64000}
                else:
                    complete = observe_turn(provider, PROMPT)
                    assert complete["stop_reason"] == "end_turn" and complete["chunks"] > 1
                    assert complete.pop("text").strip() == "2 + 2 = 4"
                    usage = complete["usage_reported_by_acp"]
                    assert usage["inputTokens"] > 0 and usage["outputTokens"] > 0
                    cancelled = observe_turn(provider, CANCEL_PROMPT, cancel=True)
                    assert cancelled["cancel_sent_after_text"] and cancelled["stop_reason"] == "cancelled"
                    del cancelled["text"]
                    completion = {"completed_turn": complete, "cancelled_turn": cancelled,
                                  "cancelled_usage_attributable_to_turn": False}
        finally:
            process.terminate()
            try:
                process.wait(timeout=3)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=3)
    generation = requests(log)
    expected_generation = {"model": MODEL, "stream": True, "tool_count": 0}
    assert generation == ([expected_generation] * 2 if mode == "lmstudio" else [])
    return {**capabilities, "session_new": True, "network_interfaces": interfaces,
            "generation_requests": generation, **completion}


def main():
    archive = Path(os.environ["REDDINGTON_TEST_HERMES_ARCHIVE"]).resolve(strict=True)
    venv = Path(os.environ["REDDINGTON_TEST_HERMES_VENV"]).resolve(strict=True)
    runtime = (venv / "bin/python").resolve(strict=True).parent.parent
    if sha256(archive) != HERMES_ARCHIVE_SHA:
        raise ValueError("Hermes archive does not match the pinned hash")
    with TemporaryDirectory(prefix="reddington-hermes-acp-probe-") as directory:
        root = Path(directory)
        fixtures = root / "fixtures"
        fixtures.mkdir()
        with tarfile.open(archive, "r:gz") as source:
            source.extractall(fixtures, filter="data")
        hermes = fixtures / f"hermes-agent-{HERMES_SHA}"
        program, weights = pinned_model(fixtures)
        # Expose only experiment source, upstream runtimes and the model to the namespace.
        for name in ("integrations/__init__.py", "integrations/acp.py", "integrations/models.py",
                     "integrations/stdio.py", "tests/hermes_acp_local_probe.py", "tests/llama_fixture.py",
                     "docs/phase-1/evidence/continuity-006-offline.json"):
            target = fixtures / name
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / name, target)
        modes = {}
        for mode in ("custom", "lmstudio"):
            profile = root / mode
            profile.mkdir(mode=0o700)
            command = ["/usr/bin/python3", str(fixtures / "tests/hermes_acp_local_probe.py"),
                       "--isolated", mode, str(hermes), str(venv), str(program), str(weights)]
            result = subprocess.run(
                sandbox_command(command, profile, [fixtures, weights, venv, runtime]),
                check=True, capture_output=True, text=True, timeout=110, stdin=subprocess.DEVNULL,
            )
            modes[mode] = json.loads(result.stdout)
    print(json.dumps({"hermes": "v1.0.3", "hermes_sha": HERMES_SHA,
                      "hermes_archive_sha256": HERMES_ARCHIVE_SHA, "llama_cpp": PIN["llama_cpp"],
                      "llama_archive_sha256": PIN["llama_archive_sha256"],
                      "weights_sha256": PIN["weights_sha256"], "context_tokens": CONTEXT,
                      "maximum_output_tokens": OUTPUT, "synthetic_input": True, "modes": modes}, indent=2))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--isolated", choices=("custom", "lmstudio"))
    parser.add_argument("paths", nargs="*", type=Path)
    args = parser.parse_args()
    if args.isolated:
        print(json.dumps(exercise(args.isolated, *args.paths)))
    else:
        try:
            main()
        except subprocess.CalledProcessError as error:
            sys.exit(error.stderr.strip())
