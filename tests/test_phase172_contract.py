"""Phase 172: a step waits as long as its model provider asked before it is tried again.

The running check is `studio_phase172_provider_wait_smoke.py`. This one reads
the helper's own reading of a refusal, and runs the helper against a stand-in.
"""
import datetime
import email.message
import email.utils
import importlib.util
import json
import subprocess
import sys
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
HELPER = ROOT / "integrations/openai_chat.py"


def read(path):
    return (ROOT / path).read_text(encoding="utf-8")


def helper():
    spec = importlib.util.spec_from_file_location("openai_chat_172", HELPER)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class Refusal:
    """What the helper reads of a refused call: the status and the headers."""

    def __init__(self, code, headers):
        self.code = code
        self.headers = None
        if headers is not None:
            self.headers = email.message.Message()
            for name, value in headers.items():
                self.headers[name] = value


NOW = datetime.datetime(2026, 12, 28, 12, 0, 0, tzinfo=datetime.timezone.utc)


def date(seconds):
    return email.utils.format_datetime(NOW + datetime.timedelta(seconds=seconds), usegmt=True)


class AskedWait(unittest.TestCase):
    def setUp(self):
        self.asked = helper().asked_wait_ms

    def wait(self, code, headers):
        return self.asked(Refusal(code, headers), now=NOW)

    def test_seconds_milliseconds_and_a_date_are_read(self):
        self.assertEqual(self.wait(429, {"Retry-After": "7"}), 7_000)
        self.assertEqual(self.wait(503, {"Retry-After": " 2 "}), 2_000)
        self.assertEqual(self.wait(429, {"retry-after": "7"}), 7_000)
        self.assertEqual(self.wait(429, {"retry-after-ms": "1500"}), 1_500)
        self.assertEqual(self.wait(429, {"Retry-After": date(10)}), 10_000)
        # A date that names no zone (`-0000`) is read as the universal time it is written in.
        self.assertEqual(self.wait(429, {"Retry-After": "Mon, 28 Dec 2026 12:00:10 -0000"}), 10_000)
        # The finer line wins; one that cannot be read leaves the other in force.
        self.assertEqual(self.wait(429, {"retry-after-ms": "1500", "Retry-After": "9"}), 1_500)
        self.assertEqual(self.wait(429, {"retry-after-ms": "soon", "Retry-After": "4"}), 4_000)

    def test_only_a_refusal_for_now_is_believed(self):
        for code in (400, 401, 403, 404, 408, 500, 502, 504):
            self.assertIsNone(self.wait(code, {"Retry-After": "7", "retry-after-ms": "7000"}), code)

    def test_what_names_no_wait_asks_for_none(self):
        self.assertIsNone(self.wait(429, {}))
        self.assertIsNone(self.wait(429, None))
        for line in ("0", "-3", "1.5", "soon", "", "7 seconds", date(0), date(-60), "Mon, 99 Foo 2026"):
            self.assertIsNone(self.wait(429, {"Retry-After": line}), line)
        self.assertIsNone(self.wait(429, {"retry-after-ms": "0"}))

    def test_a_long_wait_is_reported_whole_and_never_as_a_shorter_one(self):
        self.assertEqual(self.wait(429, {"Retry-After": "300"}), 300_000)
        self.assertEqual(self.wait(429, {"Retry-After": "301"}), 301_000)
        self.assertEqual(self.wait(503, {"Retry-After": "900"}), 900_000)
        self.assertEqual(self.wait(429, {"Retry-After": "3600"}), 3_600_000)
        self.assertEqual(self.wait(429, {"Retry-After": "3601"}), 3_601_000)
        self.assertEqual(self.wait(429, {"retry-after-ms": "3600001"}), 3_600_001)
        self.assertEqual(self.wait(429, {"Retry-After": date(86_400)}), 86_400_000)
        # More seconds than the caller counts: that many, not fewer and not none.
        most = 4_294_967_295_000
        self.assertEqual(helper().MAX_WAIT_MS, most)
        self.assertEqual(self.wait(429, {"Retry-After": "4294967295"}), most)
        self.assertEqual(self.wait(429, {"Retry-After": "4294967296"}), most)
        self.assertEqual(self.wait(429, {"Retry-After": "9" * 30}), most)
        self.assertEqual(self.wait(429, {"retry-after-ms": "9" * 30}), most)


class Throttled(BaseHTTPRequestHandler):
    def log_message(self, format, *args):
        return

    def do_POST(self):
        self.rfile.read(int(self.headers.get("Content-Length", "0")))
        raw = b'{"error": {"message": "slow down"}}'
        self.send_response(int(self.path.split("/")[1]))
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        if self.path.endswith("/named/chat/completions"):
            self.send_header("Retry-After", "7")
        self.end_headers()
        self.wfile.write(raw)


class HelperAnswer(unittest.TestCase):
    """The helper itself, started as the server starts it, against a provider that refuses."""

    @classmethod
    def setUpClass(cls):
        cls.peer = ThreadingHTTPServer(("127.0.0.1", 0), Throttled)
        threading.Thread(target=cls.peer.serve_forever, daemon=True).start()

    @classmethod
    def tearDownClass(cls):
        cls.peer.shutdown()
        cls.peer.server_close()

    def answer(self, status, named, stream):
        url = f"http://127.0.0.1:{self.peer.server_address[1]}/{status}/{'named' if named else 'bare'}/chat/completions"
        request = {"url": url, "model": "stand-in", "prompt": "Hello.", "api_key_env": None,
                   "classification": "standard", "locality": "local", "timeout_ms": 5_000,
                   "images": [], "system": None, "stream": stream}
        done = subprocess.run([sys.executable, "-I", "-u", str(HELPER)], input=json.dumps(request).encode(),
                              capture_output=True, timeout=30, env={"PATH": "/usr/bin:/bin"})
        self.assertEqual(done.returncode, 1, done)
        lines = done.stdout.decode().splitlines()
        self.assertEqual(len(lines), 1, lines)
        return json.loads(lines[0])

    def test_a_refusal_for_now_carries_the_wait_whether_or_not_a_stream_was_asked(self):
        for stream in (True, False):
            self.assertEqual(self.answer(429, True, stream),
                             {"ok": False, "error": "provider returned HTTP 429", "retry_after_ms": 7_000})
            self.assertEqual(self.answer(503, True, stream),
                             {"ok": False, "error": "provider returned HTTP 503", "retry_after_ms": 7_000})

    def test_any_other_refusal_reads_as_it_did(self):
        for stream in (True, False):
            self.assertEqual(self.answer(429, False, stream), {"ok": False, "error": "provider returned HTTP 429"})
            self.assertEqual(self.answer(500, True, stream), {"ok": False, "error": "provider returned HTTP 500"})


class Phase172Contract(unittest.TestCase):
    def test_the_wait_asked_reaches_the_retry_and_nothing_else(self):
        ports = read("src/ports.rs")
        self.assertIn("Throttled(u32),", ports)
        self.assertIn('Self::Transient | Self::Throttled(_) => "transient",', ports)
        self.assertIn("matches!(self, Self::Transient | Self::Throttled(_))", ports)
        model = read("src/workflow_model.rs")
        # Both ways of calling the helper read its refusal the same way.
        self.assertEqual(model.count("return Err(refusal(&body));"), 2)
        store = read("src/sqlite.rs")
        retry = store[store.index("fn fail_as("):store.index("settle_node_failure(")]
        self.assertIn("Some(crate::workflow_resilience::retry_plan(", retry)
        self.assertNotIn("retry_backoff_ms(", retry)
        self.assertIn("VALUES (?1,?2,'step.retry_scheduled',?3,?4)", retry)
        # Only a step that is to wait goes back to the queue, and for that long.
        self.assertIn("if let Some(crate::workflow_resilience::RetryPlan::After(wait)) = plan {", retry)
        # A ceiling stops the run before any retry is thought of.
        self.assertLess(retry.index("stop_at_limit("), retry.index("should_retry("))
        self.assertIn("let ready = now.saturating_add(wait);", retry)
        self.assertIn("Failure::Throttled(_) => run_time_left(&tx, claim.run_id, now)?,", retry)
        resilience = read("src/workflow_resilience.rs")
        self.assertIn("pub const MAX_PROVIDER_WAIT_MS: i64 = 300_000;", resilience)

    def test_a_wait_asked_is_never_cut_short(self):
        resilience = read("src/workflow_resilience.rs")
        plan = resilience[resilience.index("pub fn retry_plan("):resilience.index("pub fn failure_label(")]
        self.assertIn("if asked > MAX_PROVIDER_WAIT_MS {\n        return RetryPlan::AskedTooLong;", plan)
        self.assertIn("if left_ms.is_some_and(|left| wait >= left) {\n        return RetryPlan::PastRunTime;", plan)
        self.assertIn("let wait = own.max(asked);", plan)
        # No lesser of two waits anywhere in what decides a retry.
        self.assertNotIn(".min(", plan)
        self.assertNotIn("retry_wait_ms", resilience + read("src/sqlite.rs"))
        helper_text = read("integrations/openai_chat.py")
        self.assertIn("MAX_WAIT_MS = 4_294_967_295_000", helper_text)
        guide = read("docs/CONSOLIDATION_STUDIO_GUIDE.md")
        self.assertIn("| a wait longer than five minutes (301 s, 900 s, a day) | never: the step fails at once and says so |", guide)
        self.assertNotIn("| five minutes after |", guide)
        self.assertIn("is not waited for and not called\n  again", read("docs/RELEASE_READINESS.md"))

    def test_a_router_passes_a_throttled_provider_over_at_once(self):
        router = read("src/workflow_router.rs")
        self.assertIn("Err(Failure::Transient | Failure::Throttled(_)) => Err(\"provider error or timeout\".into()),", router)

    def test_the_run_events_say_when_the_next_try_is(self):
        page = read("web/editor.js")
        self.assertIn("if (event.kind === 'step.retry_scheduled') {", page)
        self.assertIn("line.append(' · Next try ', time)", page)
        live = read("src/run_events.rs")
        self.assertIn('.filter(|_| event.kind == "step.retry_scheduled"),', live)

    def test_the_smoke_is_in_ci_and_the_documents_say_what_is_not_done(self):
        self.assertIn("python3 tests/studio_phase172_provider_wait_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("Phase 172", read("CHANGELOG.md"))
        self.assertIn("## Phase 172:", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("(Phase 172)", read("docs/RELEASE_READINESS.md"))
        matrix = read("docs/PARITY_MATRIX.md")
        row = next(line for line in matrix.splitlines() if line.startswith("| provider-retry |"))
        self.assertIn("| Partial |", row)
        self.assertIn("Phase 172", row)


if __name__ == "__main__":
    unittest.main()
