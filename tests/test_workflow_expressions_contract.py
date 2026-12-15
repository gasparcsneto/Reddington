"""Reference model for the proposed pure workflow transform expression contract."""

from contextlib import closing
import json
import math
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
import unittest

from test_memory_retention_contract import writer
from test_profile_goals_contract import connect
from test_workflow_portability_contract import distinct

MAX_JSON = 65_536
MAX_FIELDS = 32
MAX_NODES = 128
MAX_DEPTH = 16
MAX_WORK = 256
MAX_EXACT = (1 << 53) - 1
MISSING = object()
OPERANDS = {
    "literal": ("value",),
    "input": ("path",),
    "default": ("value", "fallback"),
    "add": ("left", "right"),
    "concat": ("left", "right"),
    "equal": ("left", "right"),
    "if": ("test", "then", "otherwise"),
}
SCHEMA = """
CREATE TABLE publications (
    workflow TEXT NOT NULL, revision INTEGER NOT NULL, assignments TEXT NOT NULL,
    PRIMARY KEY(workflow,revision)
);
CREATE TABLE runs (
    id INTEGER PRIMARY KEY, workflow TEXT NOT NULL, revision INTEGER NOT NULL, input TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'queued', epoch INTEGER NOT NULL DEFAULT 0,
    deadline INTEGER, output TEXT, failure TEXT,
    FOREIGN KEY(workflow,revision) REFERENCES publications
);
CREATE TABLE events (
    sequence INTEGER PRIMARY KEY, run INTEGER NOT NULL REFERENCES runs(id), kind TEXT NOT NULL
);
"""


class ExpressionFailure(Exception):
    pass


def encoded(value):
    try:
        data = json.dumps(value, ensure_ascii=False, allow_nan=False, sort_keys=True, separators=(",", ":"))
        size = len(data.encode("utf-8"))
    except (RecursionError, TypeError, ValueError, UnicodeError) as error:
        raise ExpressionFailure("expression_type") from error
    if size > MAX_JSON:
        raise ExpressionFailure("payload_too_large")
    return data


def apply_value_limits(value):
    pending = [value]
    while pending:
        item = pending.pop()
        if type(item) is int and not -(1 << 63) <= item < (1 << 64):
            raise ExpressionFailure("expression_range")
        if type(item) is float and not math.isfinite(item):
            raise ExpressionFailure("expression_range")
        if isinstance(item, dict):
            pending.extend(item.values())
        if isinstance(item, list):
            pending.extend(item)
    return encoded(value)


def integer(raw):
    return -0.0 if raw == "-0" else int(raw)


def parse(raw):
    return json.loads(raw, parse_int=integer, object_pairs_hook=distinct)


def valid_path(path):
    if not isinstance(path, list) or not 1 <= len(path) <= 16:
        return False
    for part in path:
        if not isinstance(part, dict) or len(part) != 1:
            return False
        key = part.get("key")
        index = part.get("index")
        if not (isinstance(key, str) and len(key.encode("utf-8")) <= 64
                or type(index) is int and 0 <= index <= 65535):
            return False
    return True


def validate(assignments):
    if not isinstance(assignments, dict) or not 1 <= len(assignments) <= MAX_FIELDS:
        raise ValueError("invalid transform assignments")
    if any(not isinstance(key, str) or not 1 <= len(key.encode("utf-8")) <= 64 for key in assignments):
        raise ValueError("invalid assignment key")
    encoded(assignments)
    remaining = [(expr, 1) for expr in assignments.values()]
    count = 0
    while remaining:
        expr, depth = remaining.pop()
        count += 1
        if count > MAX_NODES or depth > MAX_DEPTH:
            raise ValueError("expression syntax budget")
        kind = expr.get("op") if isinstance(expr, dict) else None
        parameters = OPERANDS.get(kind) if isinstance(kind, str) else None
        if parameters is None or set(expr) != {"op", *parameters}:
            raise ValueError("unknown operator or invalid arguments")
        if kind == "literal":
            apply_value_limits(expr["value"])
        elif kind == "input":
            if not valid_path(expr["path"]):
                raise ValueError("invalid input path")
        else:
            remaining.extend((expr[param], depth + 1) for param in parameters)


class Evaluator:
    def __init__(self, value):
        self.value = value
        self.fuel = MAX_WORK

    def spend(self):
        if self.fuel == 0:
            raise ExpressionFailure("expression_budget")
        self.fuel -= 1

    def input(self, path):
        value = self.value
        for part in path:
            self.spend()
            if "key" in part and isinstance(value, dict):
                value = value.get(part["key"], MISSING)
            elif "index" in part and isinstance(value, list):
                index = part["index"]
                value = value[index] if index < len(value) else MISSING
            else:
                raise ExpressionFailure("expression_type")
            if value is MISSING:
                return value
        return value

    def require(self, value):
        if value is MISSING:
            raise ExpressionFailure("expression_missing")
        return value

    def evaluate(self, expression):
        self.spend()
        kind = expression["op"]
        if kind == "literal":
            return expression["value"]
        if kind == "input":
            return self.input(expression["path"])
        if kind == "default":
            value = self.evaluate(expression["value"])
            return self.evaluate(expression["fallback"]) if value is MISSING else value
        if kind == "if":
            test = self.require(self.evaluate(expression["test"]))
            if type(test) is not bool:
                raise ExpressionFailure("expression_type")
            return self.evaluate(expression["then" if test else "otherwise"])
        left = self.require(self.evaluate(expression["left"]))
        right = self.require(self.evaluate(expression["right"]))
        if kind == "add":
            if type(left) is not int or type(right) is not int:
                raise ExpressionFailure("expression_type")
            total = left + right
            if any(abs(value) > MAX_EXACT for value in (left, right, total)):
                raise ExpressionFailure("expression_range")
            return total
        if kind == "concat":
            if not isinstance(left, str) or not isinstance(right, str):
                raise ExpressionFailure("expression_type")
            if len(left.encode("utf-8")) + len(right.encode("utf-8")) > MAX_JSON:
                raise ExpressionFailure("payload_too_large")
            return left + right
        if any(isinstance(value, (dict, list)) for value in (left, right)):
            raise ExpressionFailure("expression_type")
        return type(left) is type(right) and left == right


def transform(assignments, input):
    validate(assignments)
    if not isinstance(input, dict):
        raise ExpressionFailure("expression_type")
    apply_value_limits(input)
    evaluator = Evaluator(input)
    fields = {}
    for key in sorted(assignments):
        value = evaluator.require(evaluator.evaluate(assignments[key]))
        encoded(value)
        fields[key] = value
    merged = input | fields
    apply_value_limits(merged)
    return merged


def publish(db, workflow, revision, assignments):
    validate(assignments)
    with writer(db):
        db.execute("INSERT INTO publications VALUES(?,?,?)", (workflow, revision, encoded(assignments)))


def submit(db, workflow, revision, value):
    with writer(db):
        return db.execute("INSERT INTO runs(workflow,revision,input) VALUES(?,?,?)",
                          (workflow, revision, apply_value_limits(value))).lastrowid


def claim(db, run, now):
    with writer(db):
        row = db.execute("""
            UPDATE runs SET state='running',epoch=epoch+1,deadline=? WHERE id=?
            AND (state='queued' OR (state='running' AND deadline<=?)) RETURNING epoch
        """, (now + 5, run, now)).fetchone()
        return row[0] if row else None


def finish(db, run, epoch, now):
    with writer(db):
        row = db.execute("""
            SELECT r.input,p.assignments FROM runs r JOIN publications p USING(workflow,revision)
            WHERE r.id=? AND r.state='running' AND r.epoch=? AND r.deadline>?
        """, (run, epoch, now)).fetchone()
        if not row:
            raise ValueError("stale lease")
        try:
            output = encoded(transform(parse(row["assignments"]), parse(row["input"])))
            state, failure = "succeeded", None
        except ExpressionFailure as error:
            state, output, failure = "dead_letter", None, str(error)
        db.execute("UPDATE runs SET state=?,output=?,failure=?,deadline=NULL WHERE id=?",
                   (state, output, failure, run))
        db.execute("INSERT INTO events(run,kind) VALUES(?,?)", (run, "step." + state))
        return output


def replay(db, run):
    row = db.execute("SELECT workflow,revision,input FROM runs WHERE id=?", (run,)).fetchone()
    return submit(db, row["workflow"], row["revision"], parse(row["input"]))


def literal(value):
    return {"op": "literal", "value": value}


def field(*parts):
    return {"op": "input", "path": [
        {"index": part} if type(part) is int else {"key": part}
        for part in parts
    ]}


def pair(op, a, b):
    return {"op": op, "left": a, "right": b}


class ExpressionContractTests(unittest.TestCase):
    def test_assignments_read_same_snapshot_and_literal_paths(self):
        source = {"number": 2, "items": [{"a.b": 6}], "": "data"}
        result = transform({
            "number": literal(10),
            "total": pair("add", field("number"), field("items", 0, "a.b")),
            "empty_key": field(""),
        }, source)
        self.assertEqual(result, source | {"number": 10, "total": 8, "empty_key": "data"})
        self.assertEqual(source["number"], 2)

    def test_missing_and_null_are_distinct_and_incompatible_traversal_fails(self):
        def fallback(expression):
            return {"op": "default", "value": expression, "fallback": literal(3)}
        result = transform({"missing": fallback(field("items", 2)), "nullable": fallback(field("empty"))},
                           {"items": [], "empty": None})
        self.assertEqual(result["missing"], 3)
        self.assertIsNone(result["nullable"])
        with self.assertRaisesRegex(ExpressionFailure, "expression_missing"):
            transform({"field": field("items", 3)}, {"items": []})
        with self.assertRaisesRegex(ExpressionFailure, "expression_type"):
            transform({"field": fallback(field("items", 0))}, {"items": {}})

    def test_typed_numbers_and_no_numeric_coercion(self):
        result = transform({
            "exact": field("large"),
            "decimal": field("decimal"),
            "minus": field("zero"),
            "bool_equality": pair("equal", literal(1), literal(True)),
            "float_equality": pair("equal", literal(1), literal(1.0)),
        }, parse('{"large":9007199254740993,"decimal":1e0,"zero":-0}'))
        self.assertEqual(result["exact"], 9007199254740993)
        self.assertIs(type(result["decimal"]), float)
        self.assertEqual(math.copysign(1.0, result["minus"]), -1.0)
        self.assertFalse(result["bool_equality"])
        self.assertFalse(result["float_equality"])
        for value, code in [(True, "expression_type"), (1.0, "expression_type"), (MAX_EXACT, "expression_range")]:
            with self.subTest(value=value), self.assertRaisesRegex(ExpressionFailure, code):
                transform({"value": pair("add", literal(1), literal(value))}, {})

    def test_only_selected_branch_runs_but_all_branches_validate(self):
        expression = {"op": "if", "test": literal(True), "then": pair("concat", literal("á"), literal("b")),
                      "otherwise": field("missing")}
        self.assertEqual(transform({"choice": expression}, {}), {"choice": "áb"})
        with self.assertRaisesRegex(ValueError, "unknown operator"):
            transform({"choice": expression | {"otherwise": {"op": "eval", "code": "42"}}}, {})
        with self.assertRaisesRegex(ExpressionFailure, "expression_type"):
            transform({"choice": expression | {"test": literal(1)}}, {})

    def test_syntax_fields_depth_paths_and_work_are_bounded(self):
        with self.assertRaisesRegex(ValueError, "duplicate"):
            parse('{"one":{"op":"literal","value":1},"one":{"op":"literal","value":2}}')
        with self.assertRaisesRegex(ValueError, "assignment"):
            validate({str(index): literal(1) for index in range(MAX_FIELDS + 1)})
        for path in ([{"key": "é" * 33}], [{"index": -1}], [{"index": True}], [{"key": "x", "index": 1}]):
            with self.assertRaisesRegex(ValueError, "path"):
                validate({"bad": {"op": "input", "path": path}})
        expression = literal(1)
        for _ in range(MAX_DEPTH):
            expression = pair("add", literal(0), expression)
        with self.assertRaisesRegex(ValueError, "syntax budget"):
            validate({"too_deep": expression})
        assignments = {str(key): field(*("a",) * 16) for key in range(MAX_FIELDS)}
        snapshot = 9
        for _ in range(16):
            snapshot = {"a": snapshot}
        validate(assignments)
        with self.assertRaisesRegex(ExpressionFailure, "expression_budget"):
            transform(assignments, snapshot)

    def test_total_syntax_nodes_and_output_bytes_are_bounded(self):
        def balanced(depth):
            return literal(0) if not depth else pair("add", balanced(depth - 1), balanced(depth - 1))
        with self.assertRaisesRegex(ValueError, "syntax budget"):
            validate({"a": balanced(6), "b": balanced(6)})
        source = {"left": "é" * 16_000, "right": "é" * 16_000}
        with self.assertRaisesRegex(ExpressionFailure, "payload_too_large"):
            transform({"copy": pair("concat", field("left"), field("right"))}, source)

    def test_preview_committed_output_and_replay_agree_after_update(self):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "model.sqlite"
            assignments = {"copied": field("value"), "sum": pair("add", field("amount"), literal(3))}
            original = {"value": {"kept": [1, 1.0]}, "amount": 1}
            expected = encoded(transform(assignments, original))
            with closing(connect(path)) as store:
                store.executescript(SCHEMA)
                publish(store, "flow", 1, assignments)
                run = submit(store, "flow", 1, original)
                epoch = claim(store, run, 1)
                self.assertEqual(finish(store, run, epoch, 2), expected)
                publish(store, "flow", 2, {"sum": literal(999)})
            with closing(connect(path)) as restarted:
                fresh = replay(restarted, run)
                self.assertEqual(finish(restarted, fresh, claim(restarted, fresh, 3), 4), expected)
                self.assertEqual(restarted.execute("SELECT revision FROM runs WHERE id=?", (fresh,)).fetchone()[0], 1)

    def test_checkpoint_rollback_and_old_lease_fencing(self):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "model.sqlite"
            with closing(connect(path)) as store:
                store.executescript(SCHEMA)
                publish(store, "flow", 1, {"copy": field("amount")})
                run = submit(store, "flow", 1, {"amount": 11})
                stale = claim(store, run, 1)
                store.executescript("CREATE TRIGGER rollback_output BEFORE INSERT ON events "
                                    "BEGIN SELECT RAISE(ABORT,'controlled failure'); END;")
                with self.assertRaisesRegex(sqlite3.IntegrityError, "controlled failure"):
                    finish(store, run, stale, 2)
                saved = store.execute("SELECT state,output FROM runs").fetchone()
                self.assertEqual(tuple(saved), ("running", None))
                store.execute("DROP TRIGGER rollback_output")
            with closing(connect(path)) as restarted:
                fresh = claim(restarted, run, 6)
                with self.assertRaisesRegex(ValueError, "stale lease"):
                    finish(restarted, run, stale, 6)
                self.assertEqual(parse(finish(restarted, run, fresh, 6)), {"amount": 11, "copy": 11})
                self.assertEqual(restarted.execute("SELECT count(*) FROM events").fetchone()[0], 1)

    def test_pure_data_failure_stores_only_code(self):
        with closing(connect(":memory:")) as store:
            store.executescript(SCHEMA)
            publish(store, "flow", 1, {"total": pair("add", field("amount"), literal(3))})
            run = submit(store, "flow", 1, {"amount": "private data"})
            finish(store, run, claim(store, run, 1), 2)
            saved = store.execute("SELECT state,output,failure FROM runs").fetchone()
            self.assertEqual(tuple(saved), ("dead_letter", None, "expression_type"))
            self.assertEqual(store.execute("SELECT kind FROM events").fetchone()[0], "step.dead_letter")


if __name__ == "__main__":
    unittest.main()
