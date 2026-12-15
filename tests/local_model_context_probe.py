"""Measure chat input and output capacity on the pinned local llama.cpp peer."""

import hashlib
import http.client
import json
import re
import socket
import subprocess
from contextlib import contextmanager
from pathlib import Path
from tempfile import TemporaryDirectory

from llama_fixture import PIN, pinned_model, port, wait_ready

CONTEXT = 768
RESERVE = 96
MAX_TEXT_BYTES = 4096
MAX_RESPONSE_BYTES = 128 * 1024
MAX_EVENT_BYTES = 16 * 1024


@contextmanager
def connect(address, path, payload=None):
    connection = http.client.HTTPConnection("127.0.0.1", address, timeout=15)
    try:
        options = {} if payload is None else {
            "body": json.dumps(payload).encode(),
            "headers": {"Content-Type": "application/json"},
        }
        connection.request("GET" if payload is None else "POST", path, **options)
        yield connection.getresponse()
    finally:
        connection.close()


def read_json(response):
    data = response.read(MAX_RESPONSE_BYTES + 1)
    if len(data) > MAX_RESPONSE_BYTES:
        raise ValueError("model probe received oversized JSON")
    return json.loads(data)


def control(address, path, payload=None):
    with connect(address, path, payload) as response:
        if response.status != 200:
            raise ValueError(f"{path} returned HTTP {response.status}")
        return read_json(response)


def messages(repetitions):
    content = json.dumps({
        "input": "Continue with a numbered list.",
        "skill": {"trust": "data", "text": " a" * repetitions},
        "memory": {"trust": "data", "text": "Uma nota sintética de teste."},
    }, ensure_ascii=False, separators=(",", ":"))
    return [{"role": "user", "content": content}]


def token_count(address, chat, *, parse_special=True, add_special=True):
    rendered = control(address, "/apply-template", {"messages": chat})
    tokenized = control(address, "/tokenize", {
        "content": rendered["prompt"],
        "parse_special": parse_special,
        "add_special": add_special,
    })
    tokens = tokenized["tokens"]
    if any(type(token) is not int for token in tokens):
        raise ValueError("expected token IDs")
    return len(tokens)


def match_target(address, target):
    low, high = 0, 1024
    while low <= high:
        repetitions = (low + high) // 2
        chat = messages(repetitions)
        count = token_count(address, chat)
        if count == target:
            assert len(chat[0]["content"].encode()) <= MAX_TEXT_BYTES
            return chat
        if count < target:
            low = repetitions + 1
        else:
            high = repetitions - 1
    raise ValueError(f"no synthetic chat input at {target} tokens")


def chat_completion(address, chat, reserve, marker):
    payload = {
        "messages": chat,
        "stream": True,
        "stream_options": {"include_usage": True},
        "max_tokens": reserve,
        "ignore_eos": True,
        "cache_prompt": False,
        "temperature": 0,
        "logit_bias": {str(marker): 100},
    }
    with connect(address, "/v1/chat/completions", payload) as response:
        result = {"http_status": response.status}
        if response.status != 200:
            fault = read_json(response)["error"]
            result.update(error_type=fault.get("type"), error_code=fault.get("code"))
            for key in ("n_prompt_tokens", "n_ctx"):
                if type(fault.get(key)) is int:
                    result[key] = fault[key]
            return result
        if response.headers.get_content_type() != "text/event-stream":
            raise ValueError("expected SSE from the local model")
        for _ in range(1024):
            line = response.readline(MAX_EVENT_BYTES + 1)
            if not line or len(line) > MAX_EVENT_BYTES:
                break
            if not line.startswith(b"data:"):
                continue
            data = line[5:].strip()
            if data == b"[DONE]":
                result["done"] = True
                break
            frame = json.loads(data)
            if "error" in frame:
                result["error_type"] = frame["error"].get("type")
                break
            for choice in frame.get("choices", []):
                if choice.get("finish_reason"):
                    result["finish_reason"] = choice["finish_reason"]
            usage = frame.get("usage")
            if usage:
                for key in ("prompt_tokens", "completion_tokens"):
                    if type(usage.get(key)) is int:
                        result[key] = usage[key]
    return result


def observation(result, counted, reserve):
    if result["http_status"] != 200:
        return "http_refusal"
    if (not result.get("done") or result.get("error_type")
            or "prompt_tokens" not in result or "completion_tokens" not in result):
        return "incomplete"
    if result["prompt_tokens"] != counted:
        return "prompt_count_mismatch"
    if result["completion_tokens"] < reserve:
        return "short_output"
    if result["completion_tokens"] > reserve:
        return "excess_output"
    return "requested_output"


@contextmanager
def server(program, weights, logs, extra):
    address = port()
    args = [str(program), "--host", "127.0.0.1", "--port", str(address), "-m", str(weights),
            "-c", str(CONTEXT), "-t", "1", "-ngl", "0", "--parallel", "1", *extra]
    with logs.open("w") as handle, subprocess.Popen(args, stdout=handle, stderr=handle) as process:
        try:
            wait_ready(process, address)
            yield address
        finally:
            process.terminate()
            try:
                process.wait(timeout=3)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


def observe_case(address, chat, counted, logs, reserve, marker):
    offset = logs.stat().st_size
    result = chat_completion(address, chat, reserve, marker)
    with logs.open("rb") as handle:
        handle.seek(offset)
        recent = handle.read(MAX_RESPONSE_BYTES)
    return {
        "input_utf8_bytes": len(chat[0]["content"].encode()),
        "rendered_prompt_tokens": counted,
        "requested_output_tokens": reserve,
        **result,
        "observation": observation(result, counted, reserve),
        "context_shift_log_entries": len(re.findall(rb"context shift, n_keep\s*=", recent)),
    }


def main():
    interfaces = [name for _, name in socket.if_nameindex()]
    if interfaces != ["lo"]:
        raise ValueError("run this probe in a network namespace with only loopback")
    targets = sorted({boundary + delta for boundary in (CONTEXT - RESERVE, CONTEXT)
                      for delta in (-1, 0, 1)})
    with TemporaryDirectory(prefix="reddington-model-context-") as tmp:
        root = Path(tmp)
        program, weights = pinned_model(root)
        modes = []
        target_messages = {}
        for name, extra in (
            ("default", []),
            ("no_context_shift", ["--no-context-shift"]),
            ("context_shift", ["--context-shift"]),
        ):
            log = root / (name + ".log")
            with server(program, weights, log, extra) as address:
                props = control(address, "/props")
                assert props["total_slots"] == 1
                assert props["default_generation_settings"]["n_ctx"] == CONTEXT
                marker, = control(address, "/tokenize", {
                    "content": " x", "parse_special": False, "add_special": False,
                })["tokens"]
                calibration = [{"role": "user", "content": "Explique este exemplo sintético."}]
                counted = token_count(address, calibration)
                calibration_case = observe_case(address, calibration, counted, log, 4, marker)
                assert calibration_case["observation"] == "requested_output"
                calibration_case["tokens_without_special_parsing"] = token_count(
                    address, calibration, parse_special=False,
                )
                if not target_messages:
                    target_messages = {target: match_target(address, target) for target in targets}
                cases = []
                for target, chat in target_messages.items():
                    assert token_count(address, chat) == target
                    cases.append(observe_case(address, chat, target, log, RESERVE, marker))
                template = props.get("chat_template")
                modes.append({
                    "mode": name,
                    "extra_flags": extra,
                    "slot_context_tokens": props["default_generation_settings"]["n_ctx"],
                    "slots": props["total_slots"],
                    "output_marker_token_id": marker,
                    "template_sha256": hashlib.sha256(template.encode()).hexdigest() if template else None,
                    "calibration": calibration_case,
                    "boundary_cases": cases,
                })
    print(json.dumps({
        "llama_cpp": PIN["llama_cpp"],
        "llama_archive_sha256": PIN["llama_archive_sha256"],
        "weights": PIN["weights"],
        "weights_sha256": PIN["weights_sha256"],
        "weights_revision": PIN["weights_revision"],
        "network_interfaces": interfaces,
        "model_threads": 1,
        "gpu_layers": 0,
        "output_reserve_tokens": RESERVE,
        "prediction_controls": {
            "ignore_eos": True, "cache_prompt": False, "temperature": 0, "output_marker_bias": 100,
        },
        "modes": modes,
    }, indent=2))


if __name__ == "__main__":
    main()
