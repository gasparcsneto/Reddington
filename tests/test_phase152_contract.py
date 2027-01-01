"""Phase 152: the OpenAPI document, what it may say and where it is wired.

The running check is `studio_phase152_openapi_smoke.py`; this one needs no server.
"""
import json
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase152ContractTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.document = json.loads(read("src/openapi.json"))
        cls.sources = "\n".join(path.read_text() for path in sorted((ROOT / "src").glob("*.rs")))

    def operations(self):
        for path, item in self.document["paths"].items():
            for method, operation in item.items():
                yield method, path, operation

    def test_the_document_names_this_server(self):
        info = self.document["info"]
        version = re.search(r'^version = "([^"]+)"', read("Cargo.toml"), re.M).group(1)
        self.assertEqual(self.document["openapi"], "3.1.0")
        self.assertEqual(info["version"], version)
        self.assertEqual(info["license"]["identifier"], "Apache-2.0")
        # It says what it leaves out.
        self.assertIn("The Studio itself uses more routes than are listed here", info["description"])

    def test_every_path_is_a_route_of_the_server(self):
        for path in self.document["paths"]:
            self.assertIn(f'"{path}"', self.sources, path)

    def test_every_operation_says_who_may_call_it_and_what_it_answers(self):
        names = set()
        for method, path, operation in self.operations():
            where = f"{method} {path}"
            self.assertNotIn(operation["operationId"], names, where)
            names.add(operation["operationId"])
            self.assertIn(operation["security"], ([], [{"studio": []}], [{"publication": []}, {}], [{"waitWebhook": []}]), where)
            self.assertTrue(operation["summary"] and operation["tags"], where)
            self.assertTrue(any(status.startswith("2") for status in operation["responses"]), where)
            if operation["security"] == [{"studio": []}]:
                # With sign-in on, a call without a token is refused before the route.
                self.assertIn("401", operation["responses"], where)
        self.assertEqual(len(names), 30)
        self.assertIn("systemDiagnostics", names)
        wait = self.document["paths"]["/api/webhooks/local/v1/waits/{id}/{node_id}"]["post"]
        self.assertEqual(wait["security"], [{"waitWebhook": []}])

    def test_a_published_endpoint_never_asks_for_the_studios_key(self):
        for method, path, operation in self.operations():
            if path.startswith(("/api/run/", "/v1/", "/mcp/")):
                self.assertNotIn({"studio": []}, operation["security"], path)
        self.assertEqual(self.document["paths"]["/mcp"]["post"]["security"], [{"studio": []}])

    def test_no_secret_is_part_of_the_document(self):
        text = read("src/openapi.json")
        publication = self.document["components"]["schemas"]["Publication"]["properties"]
        self.assertIn("auth_env_var", publication)
        self.assertIn("never stored or returned", publication["auth_env_var"]["description"])
        for name in ("api_key", "password", "client_secret", "token_sha256"):
            self.assertNotIn(f'"{name}"', text, name)
        # The only tokens in it are the two a caller holds: the one sent to sign in, the session it gets.
        holders = [name for name, schema in self.document["components"]["schemas"].items()
                   if "token" in schema.get("properties", {})]
        self.assertEqual(sorted(holders), ["Session", "SignIn"])

    def test_the_server_serves_the_file_of_the_repository_to_readers(self):
        api = read("src/openapi_api.rs")
        self.assertIn('const DOCUMENT: &str = include_str!("openapi.json");', api)
        self.assertIn('.route("/api/openapi.json", get(document))', api)
        self.assertIn(".merge(openapi_api::routes())", read("src/main.rs"))
        self.assertIn('("/api/openapi.json", Viewer, Owner),', read("src/access_roles.rs"))
        # No store, no table: the route reads nothing.
        for word in ("rusqlite", "db(", "CREATE TABLE", "user_version"):
            self.assertNotIn(word, api, word)

    def test_every_build_has_the_file(self):
        # The document is compiled in, so it has to be where each build copies from. It was in
        # `docs/` at first: the Docker image and the fixture build of the MCP cancel smoke
        # leave that directory out, and neither compiled.
        self.assertTrue((ROOT / "src" / "openapi.json").is_file())
        self.assertFalse((ROOT / "docs" / "openapi.json").exists())
        self.assertIn("COPY src ./src", read("Dockerfile"))
        self.assertIn("docs", read(".dockerignore").split())
        self.assertIn('for name in ("src", "integrations", "web", "branding", "studio"):', read("tests/mcp_workflow_cancel_smoke.py"))
        # Nothing else of the server is compiled in from a directory a build leaves out.
        outside = re.findall(r'include_str!\("\.\./([a-z]+)/', self.sources)
        self.assertEqual(sorted(set(outside)), ["integrations", "studio", "tests", "web"], outside)

    def test_the_studio_offers_it_without_touching_the_header(self):
        page = read("web/index.html")
        dialog = page[page.index('<div class="publish-curl">'):page.index("</dialog>", page.index('<div class="publish-curl">'))]
        self.assertIn('id="publish-download-openapi"', dialog)
        self.assertEqual(page.count("publish-download-openapi"), 1)
        script = read("web/published-apps.js")
        # Fetched with the caller's own session, so it also works with sign-in on.
        self.assertIn("request('/api/openapi.json', undefined, 'GET')", script)

    def test_ci_calls_every_operation_on_a_running_server(self):
        self.assertIn("python3 tests/studio_phase152_openapi_smoke.py", read(".github/workflows/phase-0.yml"))
        smoke = read("tests/studio_phase152_openapi_smoke.py")
        self.assertIn('assert str(status) in answers, f"{name}: the document does not list status {status}', smoke)
        self.assertIn('assert not missing, f"listed in the document and never seen: {missing}"', smoke)
        self.assertIn('assert not stale, f"said to be unprovoked, yet seen: {stale}"', smoke)


if __name__ == "__main__":
    unittest.main()
