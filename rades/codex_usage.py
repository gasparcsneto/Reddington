"""Convert a trusted executor's sanitized Codex turn record into budget evidence."""

import json
import os
import re
import stat

from rades import dispatch_budget, ledger


MAX_BYTES = 64 * 1024
MAX_NOTIFICATIONS = 128
ID = re.compile(r"[a-zA-Z0-9_-]{1,96}")
COUNTERS = (
    "inputTokens", "outputTokens", "cachedInputTokens", "reasoningOutputTokens", "totalTokens",
)


def fields(value, expected):
    if not isinstance(value, dict) or value.keys() != set(expected):
        raise ValueError("Unexpected Codex usage fields")
    return value


def identifier(value):
    if not isinstance(value, str) or not ID.fullmatch(value):
        raise ValueError("Invalid Codex thread or turn identifier")
    return value


def counters(value):
    fields(value, COUNTERS)
    if any(type(n) is not int or not 0 <= n <= dispatch_budget.MAX_COUNT for n in value.values()):
        raise ValueError("Invalid Codex cumulative usage counter")
    return value


def observation(evidence, claim):
    fields(evidence, ("binding", "baseline", "turn_id", "notifications", "calls"))
    binding = fields(evidence["binding"], ("id", "worker", "fence"))
    if type(binding["fence"]) is not int or any(binding[key] != claim[key] for key in binding):
        raise ValueError("Codex usage does not belong to the reservation")

    baseline = fields(evidence["baseline"], ("threadId", "total"))
    thread = identifier(baseline["threadId"])
    turn = identifier(evidence["turn_id"])
    start = counters(baseline["total"])
    previous = start
    calls = fields(evidence["calls"], ("threadId", "turnId", "model_calls"))
    if (calls["threadId"], calls["turnId"]) != (thread, turn):
        raise ValueError("The independent call count belongs to another turn")

    events = evidence["notifications"]
    if not isinstance(events, list) or not 2 <= len(events) <= MAX_NOTIFICATIONS:
        raise ValueError("Require a bounded sequence of usage updates and turn completion")
    for event in events[:-1]:
        fields(event, ("method", "params"))
        params = fields(event["params"], ("threadId", "turnId", "tokenUsage"))
        if event["method"] != "thread/tokenUsage/updated" or (params["threadId"], params["turnId"]) != (thread, turn):
            raise ValueError("Unexpected notification or mixed Codex turns")
        current = counters(fields(params["tokenUsage"], ("total",))["total"])
        if any(current[key] < previous[key] for key in COUNTERS):
            raise ValueError("Codex cumulative usage regressed during the turn")
        previous = current

    completion = fields(events[-1], ("method", "params"))
    params = fields(completion["params"], ("threadId", "turn"))
    finished = fields(params["turn"], ("id", "status"))
    if (completion["method"], params["threadId"], finished["id"], finished["status"]) != (
        "turn/completed", thread, turn, "completed",
    ):
        raise ValueError("Require a confirmed successful completion for this turn")

    result = {
        "source": "provider_reported",
        "receipt": "codex-turn/" + ledger.digest(ledger.canonical([thread, turn])),
        "tokens": previous["totalTokens"] - start["totalTokens"],
        "model_calls": calls["model_calls"],
    }
    dispatch_budget.observation_values(result)
    if result["model_calls"] == 0:
        raise ValueError("Codex usage requires an independent positive model call count")
    return result


def load(path):
    def unique_fields(pairs):
        result = dict(pairs)
        if len(result) != len(pairs):
            raise ValueError("Duplicate Codex usage field")
        return result

    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as source:
        metadata = os.fstat(source.fileno())
        if not stat.S_ISREG(metadata.st_mode) or metadata.st_mode & 0o077:
            raise ValueError("Use a private regular Codex usage file")
        raw = source.read(MAX_BYTES + 1)
    if len(raw) > MAX_BYTES:
        raise ValueError("Codex usage evidence exceeds the input limit")
    try:
        return json.loads(raw, object_pairs_hook=unique_fields)
    except (json.JSONDecodeError, UnicodeError, RecursionError) as error:
        raise ValueError("Invalid Codex usage JSON") from error
