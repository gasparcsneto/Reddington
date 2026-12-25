#!/usr/bin/env python3
"""Restricted Python runner for Studio schema-19 code nodes."""

from __future__ import annotations

import ast
import collections
import datetime
import io
import itertools
import json
import math
import re
import statistics
import sys
import time
import traceback
from types import MappingProxyType

ALLOWED_IMPORTS = {
    "json",
    "math",
    "re",
    "datetime",
    "statistics",
    "collections",
    "itertools",
}
BLOCKED_CALLS = {
    "open",
    "eval",
    "exec",
    "compile",
    "__import__",
    "getattr",
    "setattr",
    "delattr",
    "globals",
    "locals",
    "vars",
    "input",
    "breakpoint",
}
BLOCKED_NAMES = (BLOCKED_CALLS - {"input", "vars"}) | {
    "__builtins__",
    "__loader__",
    "__spec__",
    "__name__",
    "__file__",
    "__cached__",
}
MAX_SCRIPT = 16_384
MAX_OUTPUT = 65_536
MAX_STDOUT = 4_096
DEFAULT_TIMEOUT_MS = 2_000
MAX_TIMEOUT_MS = 5_000


class SandboxError(Exception):
    def __init__(self, kind: str, message: str):
        super().__init__(message)
        self.kind = kind
        self.message = message


class SafetyVisitor(ast.NodeVisitor):
    def visit_Import(self, node: ast.Import) -> None:
        for alias in node.names:
            root = alias.name.split(".", 1)[0]
            if root not in ALLOWED_IMPORTS or alias.name != root:
                raise SandboxError("ast", f"import of '{alias.name}' is not allowed")
        self.generic_visit(node)

    def visit_ImportFrom(self, node: ast.ImportFrom) -> None:
        if node.level:
            raise SandboxError("ast", "relative imports are not allowed")
        module = (node.module or "").split(".", 1)[0]
        if module not in ALLOWED_IMPORTS:
            raise SandboxError("ast", f"import of '{node.module}' is not allowed")
        for alias in node.names:
            if alias.name == "*":
                raise SandboxError("ast", "star imports are not allowed")
            if alias.name.startswith("__"):
                raise SandboxError("ast", f"import of '{alias.name}' is not allowed")
        self.generic_visit(node)

    def visit_Attribute(self, node: ast.Attribute) -> None:
        if node.attr.startswith("__") or node.attr.endswith("__"):
            raise SandboxError("ast", f"attribute '{node.attr}' is not allowed")
        self.generic_visit(node)

    def visit_Name(self, node: ast.Name) -> None:
        if node.id in BLOCKED_NAMES or (node.id.startswith("__") and node.id.endswith("__")):
            raise SandboxError("ast", f"name '{node.id}' is not allowed")
        self.generic_visit(node)

    def visit_Call(self, node: ast.Call) -> None:
        target = node.func
        name = None
        if isinstance(target, ast.Name):
            name = target.id
        elif isinstance(target, ast.Attribute):
            name = target.attr
        if name in BLOCKED_CALLS:
            raise SandboxError("ast", f"call to '{name}' is not allowed")
        self.generic_visit(node)

    def visit_Global(self, node: ast.Global) -> None:
        raise SandboxError("ast", "global statements are not allowed")

    def visit_Nonlocal(self, node: ast.Nonlocal) -> None:
        raise SandboxError("ast", "nonlocal statements are not allowed")

    def visit_AsyncFunctionDef(self, node: ast.AsyncFunctionDef) -> None:
        raise SandboxError("ast", "async functions are not allowed")

    def visit_Await(self, node: ast.Await) -> None:
        raise SandboxError("ast", "await is not allowed")

    def visit_AsyncFor(self, node: ast.AsyncFor) -> None:
        raise SandboxError("ast", "async for is not allowed")

    def visit_AsyncWith(self, node: ast.AsyncWith) -> None:
        raise SandboxError("ast", "async with is not allowed")


def freeze(value):
    if isinstance(value, dict):
        return MappingProxyType({str(key): freeze(item) for key, item in value.items()})
    if isinstance(value, list):
        return tuple(freeze(item) for item in value)
    return value


def thaw(value):
    if isinstance(value, MappingProxyType):
        return {key: thaw(item) for key, item in value.items()}
    if isinstance(value, tuple):
        return [thaw(item) for item in value]
    if isinstance(value, (datetime.datetime, datetime.date, datetime.time)):
        return value.isoformat()
    if isinstance(value, set):
        return [thaw(item) for item in value]
    return value


def safe_import(name, globals=None, locals=None, fromlist=(), level=0):
    if level:
        raise ImportError("relative imports are not allowed")
    root = name.split(".", 1)[0]
    if root not in ALLOWED_IMPORTS or name != root:
        raise ImportError(f"import of '{name}' is not allowed")
    return {
        "json": json,
        "math": math,
        "re": re,
        "datetime": datetime,
        "statistics": statistics,
        "collections": collections,
        "itertools": itertools,
    }[root]


SAFE_BUILTINS = {
    "abs": abs,
    "all": all,
    "any": any,
    "bool": bool,
    "dict": dict,
    "enumerate": enumerate,
    "filter": filter,
    "float": float,
    "int": int,
    "isinstance": isinstance,
    "len": len,
    "list": list,
    "map": map,
    "max": max,
    "min": min,
    "pow": pow,
    "range": range,
    "repr": repr,
    "reversed": reversed,
    "round": round,
    "set": set,
    "sorted": sorted,
    "str": str,
    "sum": sum,
    "tuple": tuple,
    "zip": zip,
    "True": True,
    "False": False,
    "None": None,
    "Exception": Exception,
    "ValueError": ValueError,
    "TypeError": TypeError,
    "KeyError": KeyError,
    "IndexError": IndexError,
    "RuntimeError": RuntimeError,
    "StopIteration": StopIteration,
    "__import__": safe_import,
}


def validate_script(script: str) -> ast.AST:
    if not isinstance(script, str) or not script.strip():
        raise SandboxError("ast", "code script must contain 1 to 16384 characters")
    if len(script) > MAX_SCRIPT:
        raise SandboxError("ast", "code script must contain 1 to 16384 characters")
    try:
        tree = ast.parse(script, mode="exec")
    except SyntaxError as error:
        raise SandboxError("syntax", f"syntax error: {error.msg} (line {error.lineno})") from error
    SafetyVisitor().visit(tree)
    return tree


def clamp_timeout(timeout_ms) -> int:
    try:
        value = int(timeout_ms)
    except (TypeError, ValueError):
        value = DEFAULT_TIMEOUT_MS
    return max(100, min(MAX_TIMEOUT_MS, value))


def execute(script: str, payload, variables, timeout_ms: int):
    tree = validate_script(script)
    compiled = compile(tree, "<studio-code>", "exec")
    frozen_input = freeze(payload if isinstance(payload, dict) else {"value": payload})
    frozen_vars = freeze(variables if isinstance(variables, dict) else {})
    stdout = io.StringIO()
    namespace = {
        "__builtins__": SAFE_BUILTINS,
        "input": frozen_input,
        "vars": frozen_vars,
        "json": json,
        "math": math,
        "re": re,
        "datetime": datetime,
        "print": lambda *args, **kwargs: print(*args, file=stdout, **kwargs),
    }
    started = time.perf_counter()
    deadline = started + (timeout_ms / 1000.0)

    def tracer(frame, event, arg):
        if time.perf_counter() > deadline:
            raise SandboxError("timeout", f"code execution exceeded {timeout_ms} ms")
        return tracer

    sys.settrace(tracer)
    try:
        exec(compiled, namespace, namespace)
        runner = namespace.get("run")
        if callable(runner):
            result = runner(frozen_input, frozen_vars)
        elif "result" in namespace:
            result = namespace["result"]
        else:
            raise SandboxError(
                "runtime",
                "code script must assign result or define run(input, vars)",
            )
    except SandboxError:
        raise
    except Exception as error:
        raise SandboxError("runtime", f"{type(error).__name__}: {error}") from error
    finally:
        sys.settrace(None)
    duration_ms = int((time.perf_counter() - started) * 1000)
    encoded = json.dumps(thaw(result), default=str)
    if len(encoded) > MAX_OUTPUT:
        raise SandboxError("runtime", "code output exceeds 64 KiB")
    captured = stdout.getvalue()
    if len(captured) > MAX_STDOUT:
        captured = captured[:MAX_STDOUT]
    return {
        "ok": True,
        "result": json.loads(encoded),
        "stdout": captured,
        "duration_ms": duration_ms,
        "timeout_ms": timeout_ms,
    }


def main() -> int:
    try:
        request = json.load(sys.stdin)
    except Exception:
        json.dump({"ok": False, "error_kind": "runtime", "error": "invalid sandbox request"}, sys.stdout)
        return 0
    mode = request.get("mode") or "execute"
    script = request.get("script") or ""
    timeout_ms = clamp_timeout(request.get("timeout_ms", DEFAULT_TIMEOUT_MS))
    try:
        if mode == "validate":
            validate_script(script)
            json.dump(
                {
                    "ok": True,
                    "validated": True,
                    "timeout_ms": timeout_ms,
                    "duration_ms": 0,
                },
                sys.stdout,
            )
            return 0
        outcome = execute(
            script,
            request.get("input") or {},
            request.get("vars") or {},
            timeout_ms,
        )
        json.dump(outcome, sys.stdout)
        return 0
    except SandboxError as error:
        json.dump(
            {
                "ok": False,
                "error_kind": error.kind,
                "error": error.message,
                "timeout_ms": timeout_ms,
            },
            sys.stdout,
        )
        return 0
    except Exception:
        json.dump(
            {
                "ok": False,
                "error_kind": "runtime",
                "error": "sandbox failed",
                "detail": traceback.format_exc().splitlines()[-1],
            },
            sys.stdout,
        )
        return 0


if __name__ == "__main__":
    raise SystemExit(main())
