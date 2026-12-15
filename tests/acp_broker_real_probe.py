"""Opt-in broker smoke test with a pinned GGUF and an isolated Unix backend."""

from contextlib import suppress
import json
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
from time import monotonic, sleep

from llama_fixture import PIN, pinned_model

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from integrations.acp_broker import CHAT, UnixBackend
from integrations.stdio import sandbox_command


def ready(model, path):
    deadline = monotonic() + 15
    while monotonic() < deadline and model.poll() is None:
        health = UnixBackend(str(path), monotonic() + .3)
        try:
            with suppress(OSError):
                health.request("GET", "/health")
                with health.getresponse() as response:
                    if response.status == 200:
                        return
        finally:
            health.finish()
        sleep(.05)
    raise TimeoutError("model socket did not become ready")


def invoke(root, policy, backend):
    front_dir = root / "frontend"
    front_dir.mkdir(mode=0o700)
    front = front_dir / "in.sock"
    policy_file = root / "policy.json"
    policy_file.write_text(json.dumps(policy))
    command = [sys.executable, "-m", "integrations.acp_broker", "--listen", str(front),
               "--backend", str(backend), "--policy", str(policy_file)]
    with subprocess.Popen(command, cwd=ROOT, stdout=subprocess.PIPE) as broker:
        try:
            deadline = monotonic() + 5
            while not front.exists() and broker.poll() is None and monotonic() < deadline:
                sleep(.025)
            client = UnixBackend(str(front), monotonic() + 20)
            try:
                request = {"model": policy["model_alias"], "stream": True, "messages": [
                    {"role": "system", "content": "Answer in one short sentence."},
                    {"role": "user", "content": "What is 2 + 2?"},
                ]}
                client.request("POST", CHAT, json.dumps(request), {"Content-Type": "application/json"})
                with client.getresponse() as response:
                    data = response.read()
                    assert response.status == 200 and data.endswith(b"data: [DONE]\n\n"), response.status
            finally:
                client.finish()
            stdout, _ = broker.communicate(timeout=4)
            assert broker.returncode == 0 and not front.exists()
        finally:
            if broker.poll() is None:
                broker.kill()
                broker.wait(3)
    frames = [json.loads(line[6:]) for line in data.splitlines()
              if line.startswith(b"data: {")]
    deltas = [choice["delta"]["content"] for frame in frames for choice in frame["choices"]
              if choice["delta"].get("content")]
    receipt = json.loads(stdout)
    assert deltas and receipt["usage"]
    return {"text_chunks": len(deltas), "clean_terminal_stream": True, "receipt": receipt}


def main():
    evidence = ROOT / "docs/phase-1/evidence/hermes-acp-unix-preflight.json"
    known = json.loads(evidence.read_text())
    policy = {"version": 1, "model_alias": "reddington-acp-fixture",
              "build_info": known["llama_cpp"], "template_sha256": known["chat_template_sha256"],
              "context_tokens": known["context_tokens"]}
    with TemporaryDirectory(prefix="reddington-acp-backend-") as directory:
        root = Path(directory)
        home = root / "model"
        home.mkdir(mode=0o700)
        binary, weights = pinned_model(root)
        backend = home / "model.sock"
        command = [str(binary), "-m", str(weights), "--host", "/home/acp/model.sock",
                   "--alias", policy["model_alias"], "-c", str(policy["context_tokens"]),
                   "-np", "1", "-t", "1", "-ngl", "0", "-n", "96", "--no-context-shift"]
        log = root / "model.log"
        with log.open("wb") as handle, subprocess.Popen(
            sandbox_command(command, home, [binary.parent, weights]), stdout=handle, stderr=handle,
        ) as model:
            try:
                ready(model, backend)
                result = invoke(root, policy, backend)
            finally:
                if model.poll() is None:
                    model.terminate()
                    try:
                        model.wait(3)
                    except subprocess.TimeoutExpired:
                        model.kill()
                        model.wait(3)
        generations = log.read_text().count("POST /v1/chat/completions")
        assert generations == 1
    print(json.dumps({
        "backend": "llama.cpp on Unix socket inside Bubblewrap",
        "llama_archive_sha256": PIN["llama_archive_sha256"], "weights_sha256": PIN["weights_sha256"],
        "policy": policy, "backend_generation_requests": generations, **result,
    }, indent=2))


if __name__ == "__main__":
    main()
