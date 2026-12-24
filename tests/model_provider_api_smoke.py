"""Exercise the local model provider registry over loopback HTTP."""

import json
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary


def call(base, path, *, method="GET", payload=None, status=200):
    body = None if payload is None else json.dumps(payload).encode()
    headers = {"Content-Type": "application/json"} if body is not None else {}
    try:
        response = urlopen(Request(base + path, body, headers, method=method), timeout=5)
    except HTTPError as error:
        response = error
    with response:
        raw = response.read()
        assert response.status == status, (path, response.status, status, raw)
        if not raw or response.headers.get_content_type() != "application/json":
            return raw
        return json.loads(raw)


def main():
    binary = test_binary()
    with TemporaryDirectory() as directory:
        with launch(binary, Path(directory) / "providers.sqlite") as base:
            listed = call(base, "/api/model-providers")
            assert listed[0]["id"] == "llama-local"
            created = call(
                base,
                "/api/model-providers",
                method="POST",
                status=201,
                payload={
                    "id": "ollama",
                    "name": "Local Ollama",
                    "kind": "openai_compatible",
                    "classification": "abliterated",
                    "locality": "local",
                    "model_id": "llama3.2",
                    "base_url": "http://127.0.0.1:11434/v1",
                    "enabled": True,
                },
            )
            assert created["classification"] == "abliterated"
            assert "api_key" not in created
            call(
                base,
                "/api/model-providers",
                method="POST",
                status=422,
                payload={
                    "id": "leaky",
                    "name": "Leaky",
                    "kind": "openai_compatible",
                    "classification": "standard",
                    "locality": "cloud",
                    "model_id": "openai/gpt-4o-mini",
                    "base_url": "https://openrouter.ai/api/v1",
                    "api_key_env": "OPENROUTER_API_KEY",
                    "api_key": "sk-secret",
                },
            )
            checked = call(base, "/api/model-providers/ollama/check", method="POST")
            assert checked["ok"] is True
            encoded = json.dumps(checked)
            assert "sk-secret" not in encoded
            call(base, "/api/model-providers/ollama", method="DELETE", status=204)
    print(json.dumps({"model_provider_api": "passed"}))


if __name__ == "__main__":
    main()
