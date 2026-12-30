#!/usr/bin/env python3
"""Restricted Python runner for Studio schema-19 code nodes.

Three walls, each of which holds without the others:

1. The script is refused before it runs if it names anything that leads out
   of the language: an attribute that starts with an underscore, the frames
   behind a generator, `str.format` on a text the check cannot read.
2. The modules a script sees are copies that hold only their public
   functions, never the real module with the modules it imported.
3. While the script runs, the interpreter refuses to open a file, start a
   process, reach the network or import a module, whoever asks.

The server starts this runner with an empty environment.
"""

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
import string
import sys
import time
from types import MappingProxyType, ModuleType, SimpleNamespace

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
# Introspection that reaches the frames of this runner, and from them the real
# modules, without one double underscore.
BLOCKED_ATTRIBUTES = {
    "gi_frame", "gi_code", "gi_yieldfrom", "cr_frame", "cr_code", "cr_await", "cr_origin",
    "ag_frame", "ag_code", "ag_await", "f_back", "f_globals", "f_locals", "f_builtins",
    "f_code", "f_trace", "tb_frame", "tb_next", "mro", "format_map",
}
# The underscore names a named tuple documents as its public methods.
ALLOWED_UNDERSCORE = {"_asdict", "_replace", "_fields", "_make", "_field_defaults"}
# What the interpreter refuses while a script runs: an event by its name, or
# a whole family by the start of its name.
DENIED_EVENTS = frozenset({
    "open", "import", "code.__new__", "function.__new__", "sys._getframe",
    "sys._current_frames", "sys._current_exceptions", "sys.addaudithook", "builtins.input",
    "builtins.input/result", "builtins.breakpoint", "array.__new__", "time.sleep",
})
DENIED_FAMILIES = (
    "os.", "subprocess.", "socket.", "shutil.", "ctypes.", "pty.", "fcntl.", "mmap.", "sqlite3.",
    "urllib.", "http.", "ftplib.", "smtplib.", "imaplib.", "poplib.", "telnetlib.", "nntplib.",
    "webbrowser.", "glob.", "pathlib.", "tempfile.", "signal.", "resource.", "syslog.",
    "marshal.", "pickle.", "gc.", "cpython.", "winreg.", "msvcrt.", "ensurepip.", "select.", "ssl.",
)
# Modules the allowed ones load from inside (`strftime`, `strptime`). A script
# cannot ask for them: its own imports are checked before it runs.
INTERNAL_IMPORTS = ("time", "_strptime")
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
        check_attribute(node.attr)
        self.generic_visit(node)

    def visit_MatchClass(self, node) -> None:
        # `case Thing(name=x)` reads the attribute `name`.
        for name in node.kwd_attrs:
            check_attribute(name)
        self.generic_visit(node)

    def visit_ClassDef(self, node: ast.ClassDef) -> None:
        raise SandboxError("ast", "class definitions are not allowed")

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
        if isinstance(target, ast.Attribute) and target.attr == "format":
            check_format(target.value)
            # The attribute was checked here, as the call it is part of.
            self.visit(target.value)
            for part in list(node.args) + [keyword.value for keyword in node.keywords]:
                self.visit(part)
            return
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


def check_attribute(name: str) -> None:
    hidden = name.startswith("_") and name not in ALLOWED_UNDERSCORE
    if hidden or name.endswith("__") or name in BLOCKED_ATTRIBUTES:
        raise SandboxError("ast", f"attribute '{name}' is not allowed")
    if name == "format":
        # Reached only for `text.format` that is not called on the spot.
        raise SandboxError("ast", "format is only allowed as a call on a text written in the script; use an f-string")


def check_format(receiver) -> None:
    """`"{0.__globals__}".format(f)` reads an attribute by name. A format is
    allowed on a text written in the script whose fields name whole values."""
    if not (isinstance(receiver, ast.Constant) and isinstance(receiver.value, str)):
        raise SandboxError("ast", "format is only allowed as a call on a text written in the script; use an f-string")
    check_fields(receiver.value, 0)


def check_fields(template: str, depth: int) -> None:
    try:
        fields = list(string.Formatter().parse(template))
    except ValueError as error:
        raise SandboxError("ast", f"format text is not valid: {error}") from error
    for _, field, spec, _ in fields:
        if field is not None and not (field == "" or field.isdigit() or field.isidentifier()):
            raise SandboxError("ast", "a format field may name a value, not a part of one; use an f-string")
        if spec:
            if depth >= 2:
                raise SandboxError("ast", "format text is nested too deeply")
            check_fields(spec, depth + 1)


def public_copy(module: ModuleType) -> SimpleNamespace:
    """What a script may use of a module: its public names, and no module."""
    names = getattr(module, "__all__", None) or [name for name in dir(module) if not name.startswith("_")]
    return SimpleNamespace(**{
        name: getattr(module, name)
        for name in names
        if not name.startswith("_") and not isinstance(getattr(module, name, None), ModuleType)
    })


MODULES = {
    name: public_copy(module)
    for name, module in (
        ("json", json), ("math", math), ("re", re), ("datetime", datetime),
        ("statistics", statistics), ("collections", collections), ("itertools", itertools),
    )
}


def close_the_doors() -> None:
    """From here on the interpreter refuses files, processes, the network and
    imports, also to code that found its way to the real modules. A hook like
    this one cannot be taken out again."""
    # What a script may need that would otherwise be loaded on first use.
    import codecs
    import unicodedata  # noqa: F401
    for encoding in ("utf-8", "ascii", "latin-1", "utf-16", "utf-32", "cp1252", "idna", "punycode",
                     "base64", "hex", "unicode_escape", "raw_unicode_escape"):
        codecs.lookup(encoding)
    datetime.datetime.strptime("2000-01-01", "%Y-%m-%d").strftime("%Y")

    def hook(event, args, denied=DENIED_EVENTS, families=DENIED_FAMILIES):
        if event in denied or event.startswith(families):
            raise SandboxError("runtime", f"'{event}' is not available to a code node")

    sys.addaudithook(hook)


def limit_resources() -> None:
    """No new file can be written and memory is bounded, whatever the script reaches."""
    try:
        import resource
        resource.setrlimit(resource.RLIMIT_FSIZE, (0, 0))
        resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
        resource.setrlimit(resource.RLIMIT_AS, (1 << 30, 1 << 30))
        resource.setrlimit(resource.RLIMIT_CPU, (8, 8))
    except (ImportError, ValueError, OSError):
        pass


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
    if name in INTERNAL_IMPORTS and name in sys.modules:
        return sys.modules[name]
    root = name.split(".", 1)[0]
    if root not in ALLOWED_IMPORTS or name != root:
        raise ImportError(f"import of '{name}' is not allowed")
    return MODULES[root]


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


def execute(script: str, payload, variables, timeout_ms: int, static_data=None):
    tree = validate_script(script)
    compiled = compile(tree, "<studio-code>", "exec")
    frozen_input = freeze(payload if isinstance(payload, dict) else {"value": payload})
    frozen_vars = freeze(variables if isinstance(variables, dict) else {})
    stdout = io.StringIO()
    namespace = {
        "__builtins__": SAFE_BUILTINS,
        "input": frozen_input,
        "vars": frozen_vars,
        "json": MODULES["json"],
        "math": MODULES["math"],
        "re": MODULES["re"],
        "datetime": MODULES["datetime"],
        "print": lambda *args, **kwargs: print(*args, file=stdout, **kwargs),
    }
    if static_data is not None:
        namespace["static_data"] = static_data
    started = time.perf_counter()
    deadline = started + (timeout_ms / 1000.0)

    def tracer(frame, event, arg):
        if time.perf_counter() > deadline:
            raise SandboxError("timeout", f"code execution exceeded {timeout_ms} ms")
        return tracer

    limit_resources()
    close_the_doors()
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
    response = {
        "ok": True,
        "result": json.loads(encoded),
        "stdout": captured,
        "duration_ms": duration_ms,
        "timeout_ms": timeout_ms,
    }
    if static_data is not None:
        if set(static_data) != {"workflow", "node"} or any(not isinstance(scope, dict) for scope in static_data.values()):
            raise SandboxError("runtime", "static data requires workflow and node objects")
        for scope in static_data.values():
            if len(json.dumps(scope, ensure_ascii=False, allow_nan=False, separators=(",", ":")).encode("utf-8")) > 4096:
                raise SandboxError("runtime", "static data exceeds 4096 bytes per scope")
        response["static_data"] = static_data
    return response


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
            request.get("static_data"),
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
    except Exception as error:
        json.dump(
            {
                "ok": False,
                "error_kind": "runtime",
                "error": "sandbox failed",
                "detail": f"{type(error).__name__}: {error}"[:300],
            },
            sys.stdout,
        )
        return 0


if __name__ == "__main__":
    raise SystemExit(main())
