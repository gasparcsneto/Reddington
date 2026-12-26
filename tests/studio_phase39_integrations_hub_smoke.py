"""Exercise the integrations hub: MCP presets, spec import, credential templates,
OAuth2 connections, plugins and the n8n converter, against real local servers."""

import base64
import hashlib
import json
import os
import sqlite3
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.parse import parse_qs, urlparse
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

MCP_TOKEN = "phase39-mcp-bearer-value"
PET_KEY = "phase39-pet-key-value"
CLIENT_ID = "phase39-client-id"
CLIENT_SECRET = "phase39-client-secret-value"
SECRETS = [MCP_TOKEN, PET_KEY, CLIENT_SECRET]
SEEN = {"mcp_auth": [], "mcp_calls": [], "pets": [], "secure": [], "token": [], "issued": []}

SPEC_YAML = """
openapi: 3.0.3
info:
  title: Pet Store
  version: "1.0"
servers:
  - url: {base}/api
components:
  securitySchemes:
    petKey:
      type: apiKey
      in: header
      name: X-Pet-Key
paths:
  /pets:
    get:
      operationId: listPets
      summary: List all pets
      parameters:
        - name: limit
          in: query
          required: true
  /pets/{{petId}}:
    get:
      operationId: getPet
      parameters:
        - name: petId
          in: path
          required: true
"""


class Handler(BaseHTTPRequestHandler):
    """An MCP server, a keyed REST API, an OAuth2 token endpoint and a spec file."""

    def log_message(self, format, *args):
        return

    def send_body(self, body, content_type="application/json", status=200, headers=()):
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        for name, value in headers:
            self.send_header(name, value)
        self.end_headers()
        self.wfile.write(body)

    def send_json(self, payload, status=200, headers=()):
        self.send_body(json.dumps(payload).encode(), status=status, headers=headers)

    def do_GET(self):
        url = urlparse(self.path)
        if url.path == "/spec.yaml":
            base = f"http://127.0.0.1:{self.server.server_address[1]}"
            self.send_body(SPEC_YAML.format(base=base).encode(), "application/yaml")
        elif url.path.startswith("/api/pets"):
            SEEN["pets"].append({"path": self.path, "key": self.headers.get("X-Pet-Key")})
            if self.headers.get("X-Pet-Key") != PET_KEY:
                return self.send_json({"error": "bad key"}, 401)
            limit = int(parse_qs(url.query).get("limit", ["1"])[0])
            self.send_json({"pets": [f"pet-{index}" for index in range(limit)], "path": url.path})
        elif url.path == "/api/secure":
            SEEN["secure"].append(self.headers.get("Authorization"))
            ok = self.headers.get("Authorization") in {f"Bearer {token}" for token in SEEN["issued"]}
            self.send_json({"granted": ok}, 200 if ok else 401)
        else:
            self.send_json({"error": "not found"}, 404)

    def do_POST(self):
        raw = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        if self.path == "/oauth/token":
            form = {key: values[0] for key, values in parse_qs(raw.decode()).items()}
            SEEN["token"].append({"form": form, "auth": self.headers.get("Authorization")})
            basic = "Basic " + base64.b64encode(f"{CLIENT_ID}:{CLIENT_SECRET}".encode()).decode()
            if self.headers.get("Authorization") != basic:
                return self.send_json({"error": "invalid_client"}, 401)
            if form.get("grant_type") == "authorization_code" and form.get("code") != "code-123":
                return self.send_json({"error": "invalid_grant"}, 400)
            if form.get("grant_type") == "refresh_token" and not form.get("refresh_token", "").startswith("refresh-"):
                return self.send_json({"error": "invalid_grant"}, 400)
            token = f"access-token-{len(SEEN['issued']) + 1}"
            SEEN["issued"].append(token)
            return self.send_json({"access_token": token, "token_type": "Bearer", "expires_in": 3600,
                                   "refresh_token": f"refresh-{len(SEEN['issued'])}"})
        request = json.loads(raw or b"{}")
        SEEN["mcp_auth"].append(self.headers.get("Authorization"))
        if "id" not in request:
            self.send_response(202)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        method = request.get("method")
        if method == "initialize":
            result = {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                      "serverInfo": {"name": "catalog-demo", "version": "1"}}
        elif method == "tools/list":
            result = {"tools": [
                {"name": "lookup", "description": "Look a topic up", "inputSchema": {"type": "object"}},
                {"name": "create_issue", "description": "Open an issue", "inputSchema": {"type": "object"}}]}
        elif method == "tools/call":
            SEEN["mcp_calls"].append(request["params"])
            result = {"content": [{"type": "text", "text": f"called {request['params']['name']}"}], "isError": False}
        else:
            return self.send_json({"jsonrpc": "2.0", "id": request["id"], "error": {"code": -32601, "message": "unknown"}})
        self.send_json({"jsonrpc": "2.0", "id": request["id"], "result": result})


def call(base, path, *, method="GET", payload=None, status=200, raw=False):
    body = None if payload is None else json.dumps(payload).encode()
    headers = {"Content-Type": "application/json"} if body is not None else {}
    try:
        response = urlopen(Request(base + path, body, headers, method=method), timeout=30)
    except HTTPError as error:
        response = error
    with response:
        data = response.read()
        assert response.status == status, (path, response.status, status, data)
        if raw:
            return data.decode()
        return json.loads(data) if data else None


def flow(workflow_id, node):
    return {"schema_version": 26, "id": workflow_id, "name": workflow_id, "permission_mode": "full_access",
            "nodes": [{"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}}, {"id": "act", **node}],
            "edges": [{"from": "start", "from_port": "main", "to": "act", "to_port": "main"}]}


def run_node(base, workflow_id, node, payload=None, expect="succeeded"):
    call(base, "/api/workflows", method="POST", status=201,
         payload={"expected_revision": None, "workflow": flow(workflow_id, node)})
    run_id = call(base, "/api/runs", method="POST", status=202,
                  payload={"workflow_id": workflow_id, "input": payload or {}})["run_id"]
    deadline = time.time() + 40
    while time.time() < deadline:
        run = call(base, f"/api/runs/{run_id}")
        if run["state"] in {"succeeded", "dead_letter", "cancelled"}:
            break
        time.sleep(0.05)
    assert run["state"] == expect, run
    text = json.dumps(run)
    assert not any(secret in text for secret in SECRETS + SEEN["issued"]), "secret leaked into a run"
    return next(step for step in run["steps"] if step["node_id"] == "act")["output"]


def main():
    binary = test_binary()
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    mock_base = f"http://127.0.0.1:{mock.server_address[1]}"
    try:
        with TemporaryDirectory() as tmp:
            os.environ.update({
                "PHASE39_MCP_TOKEN": MCP_TOKEN, "PHASE39_PET_KEY": PET_KEY,
                "PHASE39_CLIENT_ID": CLIENT_ID, "PHASE39_CLIENT_SECRET": CLIENT_SECRET,
                "REDDINGTON_ALLOW_LOCAL_WEB_EXTRACT": "1"})
            database = Path(tmp) / "phase39.sqlite"
            with launch(binary, database) as base:
                replies = []

                # Pillar 1: MCP preset catalog, one-step install, tools/list discovery.
                catalog = call(base, "/api/integrations/mcp-catalog")
                presets = {preset["id"]: preset for preset in catalog["presets"]}
                assert {"gmail", "google-drive", "google-sheets", "google-calendar", "notion", "slack", "github",
                        "linear", "jira", "trello", "stripe", "hubspot", "postgres", "mysql", "supabase",
                        "aws-s3", "airtable"} <= set(presets), sorted(presets)
                assert not presets["github"]["installed"] and "not been verified" in catalog["note"], catalog["note"]
                installed = call(base, "/api/integrations/mcp-catalog/github/install", method="POST", status=201,
                                 payload={"endpoint": f"{mock_base}/mcp", "api_key_env": "PHASE39_MCP_TOKEN"})
                replies.append(installed)
                assert installed["connector"]["id"] == "github" and installed["connector"]["secret_configured"], installed
                assert installed["discovery"]["saved"] == 2, installed
                assert SEEN["mcp_auth"] and set(SEEN["mcp_auth"]) == {f"Bearer {MCP_TOKEN}"}, SEEN["mcp_auth"]
                call(base, "/api/integrations/mcp-catalog/github/install", method="POST", status=409,
                     payload={"endpoint": f"{mock_base}/mcp"})
                call(base, "/api/integrations/mcp-catalog/gmail/install", method="POST", status=400, payload={})
                call(base, "/api/integrations/mcp-catalog/github/install", method="POST", status=400,
                     payload={"id": "other", "api_key": "raw-secret-value"})
                call(base, "/api/integrations/mcp-catalog/unknown/install", method="POST", status=404, payload={})
                catalog = call(base, "/api/integrations/mcp-catalog")
                github = next(preset for preset in catalog["presets"] if preset["id"] == "github")
                assert github["installed"] and len(github["tools"]) == 2, github
                actions = {action["id"]: action for action in call(base, "/api/integrations/actions")["actions"]}
                assert {"mcp:github:lookup", "mcp:github:create_issue"} <= set(actions), sorted(actions)
                node = actions["mcp:github:lookup"]["node"]
                node["mcp_tool"]["arguments"] = {"topic": "{{input.topic}}"}
                output = run_node(base, "p39-mcp", node, {"topic": "rust"})
                assert SEEN["mcp_calls"][-1] == {"name": "lookup", "arguments": {"topic": "rust"}}, SEEN["mcp_calls"]
                assert "called lookup" in json.dumps(output), output
                rediscovered = call(base, "/api/integrations/mcp-connectors/github/discover", method="POST")
                assert rediscovered["saved"] == 2, rediscovered

                # Pillar 2: OpenAPI YAML by URL, Postman inline, generated http nodes that run.
                package = call(base, "/api/integrations/import-spec", method="POST", status=201,
                               payload={"url": f"{mock_base}/spec.yaml"})
                assert (package["id"], package["source"], package["operation_count"]) == ("pet-store", "openapi3", 2), package
                assert package["auth"]["type"] == "api_key_header" and package["auth"]["header_name"] == "X-Pet-Key", package
                call(base, "/api/credentials", method="POST", status=201, payload={
                    "id": "pet-key", "name": "Pet key", "kind": "api_key_header", "header_name": "X-Pet-Key",
                    "env_var_name": "PHASE39_PET_KEY"})
                actions = {action["label"]: action for action in call(base, "/api/integrations/actions")["actions"]}
                list_node = actions["listPets"]["node"]
                assert list_node["http"]["url"] == f"{mock_base}/api/pets", list_node
                list_node["http"].update({"credential_profile_id": "pet-key", "allow_private_hosts": True})
                output = run_node(base, "p39-list", list_node, {"limit": 2})
                assert SEEN["pets"][-1] == {"path": "/api/pets?limit=2", "key": PET_KEY}, SEEN["pets"]
                assert "pet-1" in json.dumps(output), output
                get_node = actions["getPet"]["node"]
                get_node["http"].update({"credential_profile_id": "pet-key", "allow_private_hosts": True})
                run_node(base, "p39-get", get_node, {"petId": "rex"})
                assert SEEN["pets"][-1]["path"] == "/api/pets/rex", SEEN["pets"]
                postman = {"info": {"name": "Shop", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
                           "item": [{"name": "Get order", "request": {"method": "GET", "url": {"raw": "{{baseUrl}}/orders/:orderId"}}}]}
                preview = call(base, "/api/integrations/import-spec", method="POST",
                               payload={"spec": postman, "save": False})
                assert preview["source"] == "postman" and preview["saved"] is False, preview
                assert preview["operations"][0]["node"]["http"]["url"] == "{{input.baseUrl}}/orders/{{input.orderId}}", preview
                swagger = json.dumps({"swagger": "2.0", "info": {"title": "Legacy"}, "host": "legacy.example.com",
                                      "paths": {"/orders": {"post": {"operationId": "createOrder"}}}})
                assert call(base, "/api/integrations/import-spec", method="POST", status=201,
                            payload={"spec": swagger, "name": "Legacy API"})["source"] == "swagger2"
                call(base, "/api/integrations/import-spec", method="POST", status=400, payload={"spec": {"hello": 1}})
                call(base, "/api/integrations/import-spec", method="POST", status=400, payload={})
                listed = call(base, "/api/integrations/packages")["packages"]
                assert {item["id"] for item in listed} == {"pet-store", "legacy-api"}, listed
                assert len(call(base, "/api/integrations/packages/pet-store")["operations"]) == 2
                call(base, "/api/integrations/packages/legacy-api", method="DELETE", status=204)
                call(base, "/api/integrations/packages/legacy-api", status=404)

                # Pillar 3: credential templates and OAuth2 connections.
                templates = call(base, "/api/integrations/credential-templates")
                ids = {template["id"] for template in templates["templates"]}
                assert {"gmail", "whatsapp-evolution", "telegram", "slack", "discord", "chatwoot", "twilio", "sendgrid",
                        "notion", "github", "jira", "clickup", "trello", "linear", "todoist", "airtable", "postgres",
                        "mysql", "mongodb", "redis", "supabase", "aws-s3", "stripe", "hubspot", "pipedrive",
                        "woocommerce", "elevenlabs", "apify", "openai", "anthropic", "google-gemini", "openrouter",
                        "ollama"} <= ids, sorted(ids)
                stripe = call(base, "/api/integrations/credential-templates/stripe/apply", method="POST", status=201, payload={})
                assert (stripe["kind"], stripe["env_var_name"], stripe["base_url"]) == (
                    "bearer_token", "STRIPE_SECRET_KEY", "https://api.stripe.com/v1"), stripe
                twilio = call(base, "/api/integrations/credential-templates/twilio/apply", method="POST", status=201,
                              payload={"id": "twilio-main"})
                assert twilio["secondary_env_var_name"] == "TWILIO_AUTH_TOKEN", twilio
                call(base, "/api/integrations/credential-templates/postgres/apply", method="POST", status=400, payload={})
                call(base, "/api/integrations/credential-templates/openai/apply", method="POST", status=400,
                     payload={"api_key": "raw-secret-value"})

                call(base, "/api/integrations/oauth", method="POST", status=400, payload={
                    "id": "leaky", "name": "Leaky", "token_url": f"{mock_base}/oauth/token",
                    "client_id_env": "PHASE39_CLIENT_ID", "client_secret": CLIENT_SECRET})
                call(base, "/api/integrations/oauth", method="POST", status=400, payload={
                    "id": "leaky", "name": "Leaky", "token_url": f"{mock_base}/oauth/token",
                    "grant_type": "client_credentials", "client_id_env": "PHASE39_CLIENT_ID",
                    "client_secret_env": CLIENT_SECRET})
                machine = call(base, "/api/integrations/oauth", method="POST", status=201, payload={
                    "id": "machine", "name": "Machine", "grant_type": "client_credentials",
                    "token_url": f"{mock_base}/oauth/token", "scopes": "read write",
                    "client_id_env": "PHASE39_CLIENT_ID", "client_secret_env": "PHASE39_CLIENT_SECRET"})
                replies.append(machine)
                assert machine["status"]["client_secret_present"] and not machine["status"]["authorized"], machine
                secure = {"kind": "http", "http": {"method": "GET", "url": f"{mock_base}/api/secure",
                                                   "credential_profile_id": "machine", "allow_private_hosts": True}}
                output = run_node(base, "p39-oauth-a", secure)
                assert SEEN["secure"][-1] == "Bearer access-token-1" and "true" in json.dumps(output).lower(), (SEEN, output)
                assert SEEN["token"][-1]["form"] == {"grant_type": "client_credentials", "scope": "read write"}, SEEN["token"]
                run_node(base, "p39-oauth-b", secure)
                assert len(SEEN["issued"]) == 1, "a valid token must be reused, not requested again"
                refreshed = call(base, "/api/integrations/oauth/machine/refresh", method="POST")
                replies.append(refreshed)
                assert refreshed["status"]["authorized"] and refreshed["status"]["expires_at"], refreshed
                run_node(base, "p39-oauth-c", secure)
                assert SEEN["secure"][-1] == "Bearer access-token-2", SEEN["secure"]
                # Profile ids and OAuth connection ids share one namespace.
                call(base, "/api/credentials", method="POST", status=409, payload={
                    "id": "machine", "name": "Clash", "kind": "bearer_token", "env_var_name": "PHASE39_PET_KEY"})
                call(base, "/api/integrations/oauth", method="POST", status=409, payload={
                    "id": "pet-key", "name": "Clash", "grant_type": "client_credentials",
                    "token_url": f"{mock_base}/oauth/token", "client_id_env": "PHASE39_CLIENT_ID",
                    "client_secret_env": "PHASE39_CLIENT_SECRET"})

                user = call(base, "/api/integrations/oauth", method="POST", status=201, payload={
                    "id": "user-app", "name": "User app", "authorize_url": f"{mock_base}/oauth/authorize",
                    "token_url": f"{mock_base}/oauth/token", "scopes": "profile",
                    "client_id_env": "PHASE39_CLIENT_ID", "client_secret_env": "PHASE39_CLIENT_SECRET"})
                assert user["grant_type"] == "authorization_code" and not user["status"]["renewable"], user
                call(base, "/api/integrations/oauth/user-app/refresh", method="POST", status=400)
                begun = call(base, "/api/integrations/oauth/user-app/authorize", method="POST", payload={})
                query = {key: values[0] for key, values in parse_qs(urlparse(begun["authorize_url"]).query).items()}
                assert begun["authorize_url"].startswith(f"{mock_base}/oauth/authorize?"), begun
                assert query["client_id"] == CLIENT_ID and query["code_challenge_method"] == "S256", query
                assert query["redirect_uri"] == f"{base}/api/integrations/oauth/callback" and query["scope"] == "profile", query
                assert CLIENT_SECRET not in begun["authorize_url"], begun
                assert "not granted" in call(base, "/api/integrations/oauth/callback?error=access_denied", status=400, raw=True)
                assert "failed" in call(base, "/api/integrations/oauth/callback?state=forged&code=code-123", status=400, raw=True)
                page = call(base, f"/api/integrations/oauth/callback?state={query['state']}&code=code-123", raw=True)
                assert "Connection authorized" in page and "access-token" not in page, page
                exchange = SEEN["token"][-1]["form"]
                assert exchange["grant_type"] == "authorization_code" and exchange["redirect_uri"] == query["redirect_uri"], exchange
                challenge = base64.urlsafe_b64encode(hashlib.sha256(exchange["code_verifier"].encode()).digest()).decode().rstrip("=")
                assert challenge == query["code_challenge"], "PKCE verifier does not match the challenge"
                call(base, f"/api/integrations/oauth/callback?state={query['state']}&code=code-123", status=400, raw=True)
                user = call(base, "/api/integrations/oauth/user-app")
                replies.append(user)
                assert user["status"]["authorized"] and user["status"]["renewable"], user
                renewed = call(base, "/api/integrations/oauth/user-app/refresh", method="POST")
                assert SEEN["token"][-1]["form"]["grant_type"] == "refresh_token", SEEN["token"]
                assert SEEN["token"][-1]["form"]["refresh_token"] == "refresh-3", SEEN["token"]
                replies.append(renewed)
                listing = call(base, "/api/integrations/oauth")
                replies.append(listing)
                assert {item["id"] for item in listing["connections"]} == {"machine", "user-app"}, listing
                call(base, "/api/integrations/oauth/user-app", method="DELETE", status=204)
                call(base, "/api/integrations/oauth/user-app", status=404)

                # Pillar 4: declarative plugins at runtime and the n8n converter.
                manifest = {"manifest_version": 1, "id": "pets-plugin", "name": "Pets plugin", "version": "1.0.0",
                            "credential": {"env_var_name": "PHASE39_PET_KEY"},
                            "operations": [
                                {"id": "list", "name": "List pets", "type": "http", "http": {
                                    "method": "GET", "url": f"{mock_base}/api/pets", "allow_private_hosts": True,
                                    "query_params": {"limit": "{{input.limit}}"}, "credential_profile_id": "pet-key"}},
                                {"id": "shout", "name": "Shout", "type": "script",
                                 "script": {"script": "result = {'shout': str(input.get('word', '')).upper()}"}}]}
                assert call(base, "/api/integrations/plugins/validate", method="POST", payload=manifest)["valid"] is True
                wasm = {**manifest, "operations": [{"id": "x", "type": "wasm"}]}
                verdict = call(base, "/api/integrations/plugins/validate", method="POST", payload=wasm)
                assert verdict["valid"] is False and "WASM" in verdict["error"], verdict
                call(base, "/api/integrations/plugins", method="POST", status=400, payload=wasm)
                plugin = call(base, "/api/integrations/plugins", method="POST", status=201, payload=manifest)
                assert plugin["enabled"] is True and len(plugin["operations"]) == 2, plugin
                actions = {action["id"]: action for action in call(base, "/api/integrations/actions")["actions"]}
                assert {"plugin:pets-plugin:list", "plugin:pets-plugin:shout"} <= set(actions), sorted(actions)
                output = run_node(base, "p39-plugin-http", actions["plugin:pets-plugin:list"]["node"], {"limit": 3})
                assert SEEN["pets"][-1] == {"path": "/api/pets?limit=3", "key": PET_KEY} and "pet-2" in json.dumps(output), SEEN["pets"]
                output = run_node(base, "p39-plugin-script", actions["plugin:pets-plugin:shout"]["node"], {"word": "hey"})
                assert "HEY" in json.dumps(output), output
                off = call(base, "/api/integrations/plugins/pets-plugin", method="PATCH", payload={"enabled": False})
                assert off["enabled"] is False
                actions = {action["id"] for action in call(base, "/api/integrations/actions")["actions"]}
                assert not any(action.startswith("plugin:") for action in actions), actions
                call(base, "/api/integrations/plugins/pets-plugin", method="PATCH", payload={"enabled": True})
                assert len(call(base, "/api/integrations/plugins")["plugins"]) == 1
                call(base, "/api/integrations/plugins/pets-plugin", method="DELETE", status=204)
                call(base, "/api/integrations/plugins/pets-plugin", status=404)

                export = {"name": "Lead intake", "nodes": [
                    {"name": "When clicking", "type": "n8n-nodes-base.manualTrigger", "parameters": {}},
                    {"name": "Tag", "type": "n8n-nodes-base.set", "parameters": {"assignments": {"assignments": [
                        {"name": "stage", "value": "new"}]}}},
                    {"name": "Slack", "type": "n8n-nodes-base.slack", "parameters": {}},
                    {"name": "Note", "type": "n8n-nodes-base.stickyNote", "parameters": {}}],
                    "connections": {"When clicking": {"main": [[{"node": "Tag", "type": "main", "index": 0}]]},
                                    "Tag": {"main": [[{"node": "Slack", "type": "main", "index": 0}]]}}}
                converted = call(base, "/api/integrations/n8n/convert", method="POST", payload={"workflow": export})
                report = converted["report"]
                assert report["valid"] is True and report["dropped"] == ["Note"] and len(report["mapped"]) == 3, report
                assert any("no direct equivalent" in item["reason"] for item in report["pending"]), report
                assert "saved" not in converted and converted["bundle"]["format"] == "reddington.workflow", converted.keys()
                saved = call(base, "/api/integrations/n8n/convert", method="POST",
                             payload={"workflow": export, "save": True, "workflow_id": "lead-intake-n8n"})
                assert saved["saved"] == {"workflow_id": "lead-intake-n8n", "revision": 1}, saved.get("saved")
                stored = call(base, "/api/workflows/lead-intake-n8n")
                assert "tag" in json.dumps(stored) and "plan" in json.dumps(stored), stored
                call(base, "/api/integrations/n8n/convert", method="POST", status=400, payload={"workflow": {"nodes": []}})

                # Secret hygiene: nothing secret in any API reply or in the database file.
                leaked = [secret for secret in SECRETS + SEEN["issued"] + ["refresh-"] if secret in json.dumps(replies)]
                assert not leaked, leaked
                assert len(SEEN["issued"]) >= 4, SEEN["issued"]
            blob = b"".join(path.read_bytes() for path in Path(tmp).glob("phase39.sqlite*"))
            for secret in SECRETS + SEEN["issued"] + ["refresh-1", "code-123"]:
                assert secret.encode() not in blob, f"{secret[:12]}… was written to SQLite"
            with sqlite3.connect(database) as connection:
                version = connection.execute("PRAGMA user_version").fetchone()[0]
                assert version == 59, version
                row = connection.execute(
                    "SELECT client_id_env, client_secret_env FROM oauth_connections WHERE id='machine'").fetchone()
                assert row == ("PHASE39_CLIENT_ID", "PHASE39_CLIENT_SECRET"), row
    finally:
        mock.shutdown()
    print(json.dumps({"studio_phase39_integrations_hub": "passed"}))


if __name__ == "__main__":
    sys.exit(main())
