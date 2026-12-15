"""One framed embedding request inside the local model capsule."""

from contextlib import closing
import fcntl
import hashlib
import http.client
import io
import json
import math
import os
from pathlib import Path
import resource
import socket
import subprocess
import sys
import tarfile
from time import monotonic, sleep

ASSET_BYTES = 639_150_592
ARCHIVE_LIMIT = 32 * 1024 * 1024
RESPONSE_LIMIT = 65_536
INPUT_LIMIT = 24_704


class Rejected(ValueError):
    pass


def read_request():
    record = sys.stdin.buffer.read(INPUT_LIMIT + 1)
    if len(record) > INPUT_LIMIT:
        raise Rejected("input")
    value = json.loads(record)
    if not isinstance(value, dict) or value.keys() != {"purpose", "text"}:
        raise Rejected("input")
    purpose, text = value["purpose"], value["text"]
    limits = {"query": 256, "document": 4096}
    if not isinstance(purpose, str) or purpose not in limits or not isinstance(text, str):
        raise Rejected("input")
    if not text.strip(" \t\r\n\v\f") or "\0" in text or len(text.encode()) > limits[purpose]:
        raise Rejected("input")
    return purpose, text


def limits():
    for key, value in (
        (resource.RLIMIT_AS, 3 * 1024 ** 3),
        (resource.RLIMIT_CPU, 24),
        (resource.RLIMIT_FSIZE, ASSET_BYTES),
        (resource.RLIMIT_NOFILE, 64),
        (resource.RLIMIT_CORE, 0),
    ):
        resource.setrlimit(key, (value, value))


def get_server(manifest):
    with open("/input/llama.tar.gz", "rb") as file:
        archive = file.read(ARCHIVE_LIMIT + 1)
    if len(archive) > ARCHIVE_LIMIT or hashlib.sha256(archive).hexdigest() != manifest["runtime_archive_sha256"]:
        raise Rejected("artifact")
    with tarfile.open(fileobj=io.BytesIO(archive), mode="r:gz") as tar:
        tar.extractall("/tmp", filter="data")
    server = Path("/tmp/llama-b7966/llama-server")
    with server.open("rb") as file:
        if hashlib.file_digest(file, "sha256").hexdigest() != manifest["runtime_server_sha256"]:
            raise Rejected("artifact")
    return server


def seal_weights(manifest):
    # The host path may change while mounted. Only the verified immutable copy reaches the peer.
    digest = hashlib.sha256()
    file = os.fdopen(os.memfd_create("embedding-model", os.MFD_ALLOW_SEALING), "w+b")
    try:
        with open("/input/model.gguf", "rb") as source:
            total = 0
            while chunk := source.read(1024 * 1024):
                total += len(chunk)
                if total > ASSET_BYTES:
                    raise Rejected("artifact")
                file.write(chunk)
                digest.update(chunk)
        if total != ASSET_BYTES or digest.hexdigest() != manifest["weights_sha256"]:
            raise Rejected("artifact")
        file.flush()
        fcntl.fcntl(file.fileno(), fcntl.F_ADD_SEALS,
                    fcntl.F_SEAL_SHRINK | fcntl.F_SEAL_GROW | fcntl.F_SEAL_WRITE | fcntl.F_SEAL_SEAL)
        return file
    except BaseException:
        file.close()
        raise


def request(port, path, value=None):
    with closing(http.client.HTTPConnection("127.0.0.1", port, timeout=20)) as connection:
        if value is None:
            connection.request("GET", path)
        else:
            connection.request("POST", path, json.dumps(value), {"Content-Type": "application/json"})
        with connection.getresponse() as response:
            data = response.read(RESPONSE_LIMIT + 1)
            if (response.status != 200 or len(data) > RESPONSE_LIMIT
                    or response.headers.get_content_type() != "application/json"):
                raise Rejected("provider")
        return json.loads(data)


def generate(port, prompt, manifest):
    tokenizer = manifest["tokenizer"]
    tokens = request(port, "/tokenize", {
        "content": prompt, "add_special": tokenizer["add_special"], "parse_special": tokenizer["parse_special"],
    })["tokens"]
    if not isinstance(tokens, list) or not tokens or any(type(token) is not int or token < 0 for token in tokens):
        raise Rejected("provider")
    if len(tokens) > manifest["context_tokens"]:
        raise Rejected("context_limit")
    result = request(port, "/v1/embeddings", {"input": tokens, "encoding_format": "float"})
    if len(result["data"]) != 1 or result["usage"]["prompt_tokens"] != len(tokens):
        raise Rejected("provider")
    vector = result["data"][0]["embedding"]
    if (not isinstance(vector, list) or len(vector) != manifest["dimension"]
            or any(type(value) not in (int, float) or not abs(value) <= 1.001 for value in vector)
            or not math.isclose(math.hypot(*vector), 1, rel_tol=1e-3)):
        raise Rejected("provider")
    return {"status": "ok", "vector": vector, "prompt_tokens": len(tokens)}


def run_peer(server, weights, prompt, manifest):
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        port = listener.getsockname()[1]
    context = str(manifest["context_tokens"])
    fd = weights.fileno()
    command = [
        str(server), "-m", f"/proc/self/fd/{fd}", "--host", "127.0.0.1", "--port", str(port),
        "--embedding", "--pooling", manifest["pooling"], "-c", context, "-b", context, "-ub", context,
        "-np", "1", "-ngl", "0", "-t", "1", "-tb", "1", "--no-webui", "--no-slots",
        "--alias", "reddington-embedding",
    ]
    with subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                          stderr=subprocess.DEVNULL, pass_fds=(fd,)) as process:
        try:
            deadline = monotonic() + 4
            while monotonic() < deadline and process.poll() is None:
                try:
                    props = request(port, "/props")
                except (OSError, Rejected):
                    sleep(0.04)
                else:
                    if (props["build_info"] != "b7966-8872ad212" or props["total_slots"] != 1
                            or props["model_alias"] != "reddington-embedding"
                            or props["default_generation_settings"]["n_ctx"] != manifest["context_tokens"]):
                        raise Rejected("provider")
                    return generate(port, prompt, manifest)
            raise Rejected("provider")
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=0.25)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()


def main():
    try:
        if socket.if_nameindex() != [(1, "lo")] or Path("/workspace").exists():
            raise Rejected("isolation")
        for path in ("/input/model.gguf", "/input/llama.tar.gz"):
            if not os.statvfs(path).f_flag & os.ST_RDONLY:
                raise Rejected("isolation")
        limits()
        manifest = json.loads(sys.argv[1])
        purpose, text = read_request()
        prompt = manifest["prefixes"][purpose] + text
        server = get_server(manifest)
        with seal_weights(manifest) as weights:
            output = run_peer(server, weights, prompt, manifest)
    except Rejected as error:
        output = {"status": str(error)}
    except (OSError, ValueError, TypeError, KeyError, IndexError, AttributeError,
            OverflowError, http.client.HTTPException, tarfile.TarError):
        output = {"status": "provider"}
    print(json.dumps(output, allow_nan=False, separators=(",", ":")), flush=True)


if __name__ == "__main__":
    main()
