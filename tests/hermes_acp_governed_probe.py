"""Opt-in synthetic ACP turn through the relay, broker and pinned model."""

import argparse
from contextlib import closing, contextmanager
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tarfile
from tempfile import TemporaryDirectory
from time import monotonic, sleep

from hermes_acp_local_probe import (
    CANCEL_PROMPT, CONTEXT, HERMES_ARCHIVE_SHA, HERMES_SHA, MODEL, OUTPUT, PROMPT,
    configure, observe_turn, requests,
)
from llama_fixture import PIN, pinned_model, sha256

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from integrations.acp import Client, PEER_HOME
from integrations.acp_relay import loopback_relay
from integrations.models import AcpProvider
from integrations.stdio import sandbox_command


def inside(mode, front, hidden_backend, hermes, venv):
    interfaces = [name for _, name in socket.if_nameindex()]
    assert interfaces == ["lo"]
    assert front.is_socket() and not hidden_backend.exists()
    home = Path(PEER_HOME)
    command = ["/usr/bin/env", f"HOME={home}", f"PYTHONPATH={hermes}",
               str(venv / "bin/python"), "-P", "-m", "acp_adapter.entry"]
    cancelled = mode == "cancel"
    with loopback_relay(front, monotonic() + 39) as port:
        configure(home, port, "lmstudio")
        with closing(Client(command, home, home, 27, peer_workdir=PEER_HOME)) as client:
            assert client.initialize()["protocol_version"] == 1
            client.open_session()
            result = observe_turn(AcpProvider(client), CANCEL_PROMPT if cancelled else PROMPT,
                                  cancel=cancelled)
    text = result.pop("text")
    if cancelled:
        assert result["stop_reason"] == "cancelled" and result["cancel_sent_after_text"]
    else:
        assert result["stop_reason"] == "end_turn" and result["chunks"] > 1 and "4" in text
    return {"acp_version": 1, "namespace_interfaces": interfaces,
            "backend_socket_visible_to_hermes": False, "frontend_socket_visible_to_hermes": True,
            "turn": result}


@contextmanager
def running(command, **options):
    with subprocess.Popen(command, **options) as process:
        try:
            yield process
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(3)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(3)


def run(mode, root, hermes, venv, worker_code, program, weights):
    from acp_broker_real_probe import ready

    model_home = root / "model"
    hermes_home = root / "hermes"
    front_home = root / "front"
    for directory in (model_home, hermes_home, front_home):
        directory.mkdir(mode=0o700)
    log = root / "model.log"
    model_socket = model_home / "backend.sock"
    front = front_home / "broker.sock"
    policy = json.loads((ROOT / "docs/phase-1/evidence/hermes-acp-broker-real.json").read_text())["policy"]
    policy_file = root / "policy.json"
    policy_file.write_text(json.dumps(policy))
    model_args = [str(program), "--host", "/home/acp/backend.sock", "-m", str(weights),
                  "--alias", MODEL, "-c", str(CONTEXT), "-n", str(OUTPUT), "-t", "1",
                  "-ngl", "0", "-np", "1", "--no-context-shift", "--log-verbose"]
    broker_args = [sys.executable, "-m", "integrations.acp_broker", "--listen", str(front),
                   "--backend", str(model_socket), "--policy", str(policy_file)]
    runtime = (venv / "bin/python").resolve(strict=True).parent.parent
    with log.open("wb") as log_file, running(
        sandbox_command(model_args, model_home, [program.parent, weights]),
        stdout=log_file, stderr=log_file,
    ) as model:
        ready(model, model_socket)
        with running(broker_args, cwd=ROOT, stdout=subprocess.PIPE) as broker:
            deadline = monotonic() + 4
            while not front.is_socket() and broker.poll() is None and monotonic() < deadline:
                sleep(.025)
            assert front.is_socket()
            command = ["/usr/bin/python3", str(worker_code / "tests/hermes_acp_governed_probe.py"),
                       "--mode", mode, "--inside", str(front), str(model_socket), str(hermes), str(venv)]
            result = subprocess.run(
                sandbox_command(command, hermes_home, [worker_code, hermes, venv, runtime, front]),
                capture_output=True, text=True, stdin=subprocess.DEVNULL, timeout=42, check=True,
            )
            receipt, _ = broker.communicate(timeout=4)
            assert not front.exists()
    generated = requests(log)
    assert generated == [{"model": MODEL, "stream": True, "tool_count": 0}]
    broker_receipt = json.loads(receipt)
    if mode == "complete":
        assert broker.returncode == 0 and broker_receipt["status"] == "succeeded" and broker_receipt["usage"]
    else:
        assert broker.returncode in (0, 1) and broker_receipt["status"] in ("succeeded", "failed")
    return {**json.loads(result.stdout), "broker_receipt": broker_receipt,
            "generation_requests": generated, "broker_socket_removed": True}


def main(mode):
    archive = Path(os.environ["REDDINGTON_TEST_HERMES_ARCHIVE"]).resolve(strict=True)
    venv = Path(os.environ["REDDINGTON_TEST_HERMES_VENV"]).resolve(strict=True)
    assert sha256(archive) == HERMES_ARCHIVE_SHA
    with TemporaryDirectory(prefix="reddington-acp-governed-") as directory:
        root = Path(directory)
        with tarfile.open(archive, "r:gz") as source:
            source.extractall(root, filter="data")
        hermes = root / f"hermes-agent-{HERMES_SHA}"
        program, weights = pinned_model(root)
        worker = root / "worker"
        files = ("integrations/__init__.py", "integrations/acp.py", "integrations/acp_relay.py",
                 "integrations/models.py", "integrations/stdio.py", "tests/hermes_acp_governed_probe.py",
                 "tests/hermes_acp_local_probe.py", "tests/llama_fixture.py",
                 "docs/phase-1/evidence/continuity-006-offline.json")
        for name in files:
            target = worker / name
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / name, target)
        report = run(mode, root, hermes, venv, worker, program, weights)
    print(json.dumps({
        "hermes_sha": HERMES_SHA, "hermes_archive_sha256": HERMES_ARCHIVE_SHA,
        "llama_cpp": PIN["llama_cpp"], "llama_archive_sha256": PIN["llama_archive_sha256"],
        "weights_sha256": PIN["weights_sha256"], "synthetic_input": True, "mode": mode,
        "delegated_cgroup_enforced": False, "metrics_attributable_to_completed_acp_turn": mode == "complete",
        **report,
    }, indent=2))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--inside", nargs=4, type=Path)
    parser.add_argument("--mode", choices=("complete", "cancel"), default="complete")
    args = parser.parse_args()
    try:
        if args.inside:
            print(json.dumps(inside(args.mode, *args.inside)))
        else:
            main(args.mode)
    except subprocess.CalledProcessError as error:
        sys.exit(error.stderr.strip())
