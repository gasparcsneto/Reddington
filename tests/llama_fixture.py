"""Shared setup for local llama.cpp experiments with synthetic input."""

import hashlib
import json
import os
from pathlib import Path
import socket
import tarfile
from time import monotonic, sleep
from urllib.request import urlopen

PIN = json.loads((Path(__file__).resolve().parents[1]
                  / "docs/phase-1/evidence/continuity-006-offline.json").read_text())


def sha256(path):
    with path.open("rb") as handle:
        return hashlib.file_digest(handle, "sha256").hexdigest()


def pinned_model(directory):
    archive = Path(os.environ["REDDINGTON_TEST_LLAMA_ARCHIVE"]).resolve()
    weights = Path(os.environ["REDDINGTON_TEST_GGUF"]).resolve()
    if sha256(archive) != PIN["llama_archive_sha256"] or sha256(weights) != PIN["weights_sha256"]:
        raise ValueError("llama.cpp archive or GGUF does not match the recorded hash")
    with tarfile.open(archive, "r:gz") as bundle:
        bundle.extractall(directory, filter="data")
    return directory / "llama-b7966/llama-server", weights


def port():
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        return listener.getsockname()[1]


def wait_ready(process, address):
    deadline = monotonic() + 20
    while monotonic() < deadline and process.poll() is None:
        try:
            with urlopen(f"http://127.0.0.1:{address}/health", timeout=.3) as response:
                if response.status == 200:
                    return
        except OSError:
            sleep(.1)
    raise TimeoutError("llama.cpp did not become ready")
