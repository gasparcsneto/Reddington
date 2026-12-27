"""Contract checks for the security fixes of the whole-codebase review."""
import importlib.util
import json
import socket
import subprocess
import sys
import unittest
import urllib.error
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def body_of(source, signature):
    start = source.index(signature)
    return source[start:source.index("\n}\n", start)]


def load(path, name):
    spec = importlib.util.spec_from_file_location(name, ROOT / path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def sandbox(script, environment=None):
    done = subprocess.run(
        [sys.executable, "-I", "-S", str(ROOT / "studio/code_sandbox.py")],
        input=json.dumps({"script": script, "input": {"a": 1}, "vars": {}}),
        capture_output=True, text=True, timeout=30, env=environment or {"PATH": "/usr/local/bin:/usr/bin:/bin"})
    return json.loads(done.stdout)


# Runs with the runner's own modules in hand, as a script that got past the
# first two walls would: the third one has to hold by itself.
INSIDE = r'''
import importlib.util, os, sys
spec = importlib.util.spec_from_file_location("code_sandbox", sys.argv[1])
box = importlib.util.module_from_spec(spec); spec.loader.exec_module(box)
box.limit_resources(); box.close_the_doors()
OS = os
try:
    print("REACHED", repr(eval(sys.argv[2]))[:60])
except BaseException as error:
    print("REFUSED", type(error).__name__)
'''


class Phase64ContractTests(unittest.TestCase):
    def test_the_script_check_refuses_every_known_way_out(self):
        for script in (
            'result = {"k": str(json.codecs)}',
            'result = {"k": "{0.__globals__}".format(print)}',
            'template = "{0.__class__}"\nresult = {"k": template.format(1)}',
            'f = "{}".format\nresult = {"k": f(1)}',
            'result = {"k": "{a.real}".format_map({"a": 1})}',
            'import collections\nresult = {"k": str(collections._sys)}',
            'g = (g.gi_frame.f_back for _ in [1])\nresult = {"k": str(list(g))}',
            'result = {"k": str(int.mro())}',
            'class A:\n    pass\nresult = {}',
            'def f():\n    pass\nmatch f:\n    case object(__globals__=g):\n        result = {"k": str(g)}',
            'import os\nresult = {}',
            'result = {"k": str(__builtins__)}',
        ):
            reply = sandbox(script)
            self.assertIs(reply["ok"], False, script)

    def test_ordinary_scripts_still_run(self):
        reply = sandbox(
            'import statistics, collections, itertools\n'
            'P = collections.namedtuple("P", "a b")\n'
            'result = {"mean": statistics.mean([1, 2, 3]), "p": P(1, 2)._asdict(),\n'
            '          "year": datetime.datetime(2026, 1, 2).strftime("%Y"),\n'
            '          "day": datetime.datetime.strptime("2026-03-04", "%Y-%m-%d").day,\n'
            '          "text": "{} of {total:>3}".format(1, total=3), "f": f"{input[\'a\']:02d}",\n'
            '          "chain": list(itertools.chain([1], [2])), "found": re.findall("a+", "caab"),\n'
            '          "bytes": len("ação".encode("utf-8")), "floor": math.floor(2.5)}')
        self.assertIs(reply["ok"], True, reply)
        self.assertEqual(reply["result"], {
            "mean": 2, "p": {"a": 1, "b": 2}, "year": "2026", "day": 4, "text": "1 of   3", "f": "01",
            "chain": [1, 2], "found": ["aa"], "bytes": 6, "floor": 2})

    def test_the_interpreter_refuses_files_processes_and_the_network(self):
        for attack in (
            'OS.popen("id").read()', 'OS.system("id")', 'open("/etc/hostname").read()', 'OS.listdir("/")',
            'OS.kill(OS.getppid(), 0)', '__import__("socket").socket()', '__import__("subprocess").run(["id"])',
            'OS.open("/tmp/p64-x", OS.O_CREAT | OS.O_WRONLY)', 'OS.fork()', 'OS.remove("/tmp/p64-x")',
            '__import__("ctypes")',
        ):
            done = subprocess.run([sys.executable, "-I", "-c", INSIDE, str(ROOT / "studio/code_sandbox.py"), attack],
                                  capture_output=True, text=True, timeout=30,
                                  env={"PATH": "/usr/local/bin:/usr/bin:/bin"})
            self.assertTrue(done.stdout.startswith("REFUSED"), (attack, done.stdout, done.stderr[-200:]))

    def test_the_script_is_started_with_an_empty_environment(self):
        code = read("src/workflow_code.rs")
        start = body_of(code, "fn invoke_sandbox(request: Value) -> Result<SandboxReply> {")
        self.assertLess(start.index("command.env_clear();"), start.index(".spawn()"))
        self.assertIn('.args(["-I", "-S", "-c", SANDBOX])', start)

    def test_a_private_address_is_one_however_it_is_written(self):
        guard = load("integrations/net_guard.py", "net_guard_under_test")
        for host in ("100.100.100.200", "100.64.0.1", "::ffff:127.0.0.1", "::ffff:10.0.0.8", "64:ff9b::a9fe:a9fe",
                     "169.254.169.254", "10.1.2.3", "localhost", "app.localhost", "0.0.0.0", "224.0.0.1",
                     "2002:7f00:1::", "[::1]", "fe80::1", "fc00::1"):
            self.assertTrue(guard.private_host(host), host)
        for host in ("93.184.216.34", "2606:4700::1111", "100.63.255.255", "100.128.0.1"):
            self.assertFalse(guard.private_host(host), host)
        rust = read("src/workflow_http.rs")
        self.assertIn("(a == 100 && (64..128).contains(&b))", rust)
        self.assertIn("addr.to_ipv4_mapped()", rust)

    def test_the_connection_goes_to_the_address_that_was_checked(self):
        guard = load("integrations/net_guard.py", "net_guard_under_test")
        public = [(socket.AF_INET, socket.SOCK_STREAM, 6, "", ("93.184.216.34", 80))]
        private = [(socket.AF_INET, socket.SOCK_STREAM, 6, "", ("127.0.0.1", 80))]
        # A name that answers a private address at the moment of the connection is refused there.
        with mock.patch.object(guard.socket, "getaddrinfo", return_value=public + private):
            with self.assertRaises(urllib.error.URLError):
                guard.connect_checked(("rebind.example", 80), timeout=1)
        # One lookup, and the socket is opened to its answer, not to the name again.
        opened = []

        class Sock:
            def __init__(self, *args):
                pass

            def settimeout(self, value):
                pass

            def connect(self, address):
                opened.append(address)

            def close(self):
                pass

        with mock.patch.object(guard.socket, "getaddrinfo", return_value=public) as lookup, \
                mock.patch.object(guard.socket, "socket", Sock):
            guard.connect_checked(("site.example", 80), timeout=1)
        self.assertEqual(lookup.call_count, 1)
        self.assertEqual(opened, [("93.184.216.34", 80)])
        for helper in ("integrations/http_request.py", "integrations/web_extract.py"):
            source = read(helper)
            self.assertIn("guarded_opener(", source, helper)
            self.assertNotIn("def private_host(", source, helper)

    def test_a_key_is_not_carried_to_another_site(self):
        extract = read("integrations/web_extract.py")
        self.assertIn("if extra_headers and origin(current) == first:", extract)
        for helper in ("integrations/openai_chat.py", "integrations/oauth_token.py", "integrations/mcp_call.py"):
            source = read(helper)
            self.assertIn("send_fixed(", source, helper)
            self.assertNotIn("urllib.request.urlopen(", source, helper)
        chat = read("integrations/openai_chat.py")
        self.assertIn('return fail("provider reported an error while answering")', chat)
        self.assertIn('return fail("provider stream ended before the answer was complete")', chat)
        self.assertIn("response.readline(MAX_LINE + 1)", chat)

    def test_agent_file_tools_do_not_follow_a_link_out(self):
        tools = read("src/agent_tools.rs")
        resolve = body_of(tools, "pub fn resolve_path(root: &Path, relative: &str) -> Result<PathBuf> {")
        self.assertIn("while existing.symlink_metadata().is_err() {", resolve)
        self.assertNotIn("while !existing.exists()", resolve)
        self.assertIn("name == crate::sandbox::SESSIONS_DIR", resolve)
        shell = body_of(tools, "pub async fn shell_run(")
        self.assertIn("tokio::spawn(keep_tail(pipe))", shell)
        self.assertNotIn("wait_with_output", shell)

    def test_the_studio_is_not_published_to_the_network(self):
        compose = read("docker-compose.yml")
        self.assertIn('- "127.0.0.1:3217:3217"', compose)
        self.assertIn('- "127.0.0.1:11434:11434"', compose)
        self.assertNotIn('- "3217:3217"', compose)
        self.assertIn("reddington::ops_guard::open_without_sign_in(address, identity.is_some())", read("src/main.rs"))

    def test_the_workspace_in_the_address_counts(self):
        for path, handler in (
            ("src/workflow_cache_api.rs", "async fn test_cache("), ("src/workflow_cache_api.rs", "async fn clear_cache("),
            ("src/workflow_data_table_api.rs", "async fn test_data_table("), ("src/workflow_notify_api.rs", "async fn test_notify("),
            ("src/workspace_tables_api.rs", "async fn create_table("), ("src/workflow_web_extract_api.rs", "async fn test_web_extract("),
        ):
            body = body_of(read(path), handler)
            self.assertIn("if request.workspace_id.is_none() {", body, handler)
            self.assertIn('query_value(query.as_deref(), "workspace_id")', body, handler)
        chat = read("src/studio_chat_api.rs")
        self.assertEqual(chat.count("multimodal_context_in("), 2)
        self.assertNotIn("workflow_media::multimodal_context(", chat)

    def test_credentials_are_not_imported_or_shared(self):
        convert = read("src/n8n_convert.rs")
        self.assertIn("fn written_credential(name: &str, value: &str) -> bool {", convert)
        self.assertIn("without_written_credentials(&url)", convert)
        oauth = read("src/oauth_connections.rs")
        self.assertIn("differs only in case or punctuation", oauth)
        hub = read("src/integrations_hub_api.rs")
        routes = body_of(hub, "pub fn routes() -> Router<Store> {")
        self.assertNotIn("oauth/callback", routes)
        self.assertIn('Router::new().route("/api/integrations/oauth/callback", get(oauth_callback))', hub)
        self.assertIn(".merge(integrations_hub_api::public_routes())", read("src/main.rs"))
        for path in ("src/workflow_web_extract.rs", "src/workflow_notify.rs"):
            self.assertIn("credential_profile_id: self.credential_profile_id.clone(),", read(path), path)

    def test_the_smoke_is_wired_into_ci(self):
        self.assertIn("python3 tests/studio_phase64_review_security_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 64)", read("CHANGELOG.md"))
        self.assertIn("## Phase 64", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))


if __name__ == "__main__":
    unittest.main()
