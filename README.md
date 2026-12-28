<p align="center">
  <img src="branding/logo/reddington.png" alt="Reddington" width="240">
</p>

# Reddington

**High-performance visual orchestration platform** for autonomous AI agents, intelligent workflows, persistent memory, continuous learning and multi-agent collaboration.

Reddington combines an **N8N-style node graph** with a **Cloudroom-style Chat / Split studio**. Every capability is visually navigable, inspectable, and composable on the canvas as well as from Chat / Split. Workflows stay on **schema-26**.

## Consolidated Visual Studio (N8N Graph + Cloudroom Chat)

The Studio on `consolidate/v0.1-editor` is the recommended entry point. `main` still holds only the initial commit.

## Architecture

```
N8N canvas / Cloudroom Chat+Split
        ↓
Studio UI + REST + published apps
        ↓
Rust runtime + local worker + SQLite
        ↓
Policy / approvals / node executors
        ↓
Models (standard/abliterated, local/cloud) · MCP · files · tables · cache
```

- Visual workflow editor: searchable categorized palette, nodes, edges, groups, inspector, replay, profiler
- Durable execution engine (Rust + SQLite)
- Multi-model provider registry with env-var-only secrets (`api_key_env`)
- Published APIs, live webhooks, cron schedules, and workspace data

`Cmd/Ctrl+K` opens the command palette. `/` focuses **Search Nodes** when you are not typing in a field.

## Schema-26 node catalog

| Category | Nodes |
|---|---|
| Triggers & I/O | `trigger`, `media`, `web_extract`, `http`, `mcp_pure`, `notify` |
| AI & Agents | `llm`, `agent`, `crew`, `router`, `compare` |
| Data & Memory | `data_table`, `knowledge`, `memory`, `cache`, `set`, `transform`, `code` |
| Flow & Control | `condition`, `switch`, `loop`, `wait`, `join`, `batch`, `subworkflow` |
| Safety & Ops | `guardrail`, `checkpoint`, `human_input` |

Saving a newer node can bump `schema_version` up to 26. Older revisions keep their original schema.

## Quickstart (local)

Requires Rust (`rustup`) and `python3`.

```sh
cargo run --locked
```

Open **http://127.0.0.1:3217**. SQLite defaults to `.reddington/workflows.sqlite`.

### Headless runs

`reddington run` executes one workflow through the same SQLite queue and worker as the Studio, without starting the HTTP server:

```sh
cargo run --locked -- run --workflow tests/fixtures/workflow-headless-pipeline.json --input '{"query":"alpha","reply":"hello"}'
cargo run --locked -- run --workflow phase35-headless --input-file input.json --timeout 120
cargo run --locked -- run --workflow summarise-docs --attach report.pdf --attach notes.txt
```

`--attach FILE` (up to 8, 10 MiB each) stores a local file in the workflow's workspace File Vault and lists it under `input.attachments`, where `media` nodes and multimodal models pick it up.

`--workflow` takes a workflow JSON file (a bare document, a `{"workflow": ...}` publication, or a Studio **Export JSON** bundle) or the id of a stored workflow. A file is published as a new revision only when it differs from the stored one. The final run view is printed as JSON. Exit codes: `0` succeeded, `1` failed / dead-letter / cancelled, `2` timed out and cancelled, `3` paused for human input, `64` invalid invocation. Secrets are never accepted as flags; nodes keep resolving `api_key_env` names from the environment. The toolbar **Copy CLI** button copies the command for the open workflow.

### Workflows as files, and the audit log, from a shell

```sh
reddington export daily-report > daily-report.json        # one workflow, the Studio's Export JSON bundle
reddington export --all --out workflows/                   # one file per workflow (add --workspace ID for one workspace)
reddington import workflows/*.json --workspace lab         # new workflows; an id that is taken gets another
reddington import workflows/*.json --replace               # next revision of the workflow with that id; unchanged files write nothing
reddington audit --entity workflow --limit 20 --format csv # the workspace audit log
```

They open the same SQLite file as the Studio (`REDDINGTON_DB`), with or without a server running. See `docs/CONSOLIDATION_STUDIO_GUIDE.md` ("Phase 161").

When the server does not start or a step does not work, ask the installation first:

```sh
reddington doctor          # one line per check: ok, WARNING, FAILED or skipped, with what to do
reddington doctor --json   # the same as JSON; exit code 1 when a check failed
```

It needs no server. It reads the settings a start refuses (address, members file, workers, sandbox, harnesses, limits) and reports every wrong one instead of stopping at the first, looks at the database file and its layout, and runs the Studio's self-check on it: reads, writes, SQLite's own integrity check, helper scripts, model providers and credential profiles whose key variable is not set, and failed runs waiting in the dead-letter queue. Run it with the same environment variables as the server. It shows the names of variables, never what they hold. It is not read-only on a database of this binary's layout: it opens it as the server does, and the write check commits one transaction that leaves no table and no row behind. See `docs/CONSOLIDATION_STUDIO_GUIDE.md` ("Phase 178").

| Variable | Purpose |
|---|---|
| `REDDINGTON_ADDR` | Bind address. Loopback unless `REDDINGTON_CONTAINER=1`. |
| `REDDINGTON_PUBLIC_HOSTS` | Host names (comma-separated, up to eight) under which webhooks, channel inbound routes, published apps and the OAuth callback answer callers from outside. Unset: only `localhost` and `127.0.0.1` are answered. The editor and the rest of the API never answer under these names. |
| `REDDINGTON_DB` | SQLite path |
| `REDDINGTON_DATA_DIR` | Data directory; used when `REDDINGTON_DB` is unset (`$REDDINGTON_DATA_DIR/workflows.sqlite`) |
| `REDDINGTON_LLAMA_PORT` | Optional local llama.cpp port for `llama-local` |
| `OLLAMA_BASE_URL` | Optional Ollama origin for discovery (`http://localhost:11434`) |

Copy [`.env.example`](.env.example) for optional names. Values stay empty in git. Secrets are referenced only through environment variable names.

The local development server assumes a **single trusted local operator**.

## Quickstart (Docker + optional Ollama)

```sh
docker compose up --build
```

Studio: **http://127.0.0.1:3217**. SQLite and workspace files persist in the `reddington-data` volume (`/data`).

The compose file publishes the Studio (and Ollama) on `127.0.0.1` only. Without sign-in the Studio obeys whoever can reach its port, so before publishing it to a network turn sign-in on (`REDDINGTON_AUTH_FILE`, see *Access roles*). Outside a container the server only listens on a loopback address; inside one it prints a warning when it starts without sign-in.

Local standard / abliterated Ollama models:

```sh
docker compose --profile local-ai up --build
```

Then Discover Models, or register `http://ollama:11434/v1` / `http://host.docker.internal:11434/v1`. Pull models with `docker compose --profile local-ai exec ollama ollama pull llama3.2`.

## Key API endpoints

| Endpoint | Purpose |
|---|---|
| `GET /api/system/health` | Read-only readiness: schema 32, node kinds, templates, providers, DB counts, runtime. Env **names** and `configured` only. |
| `POST /api/expressions/preview` | Render `{{ ... }}` templates against upstream pins, run outputs, variables, and trigger/input |
| `GET /api/dlq` | List dead-letter runs for inspect, replay, or dismiss |
| `GET /api/chat/sessions` | Persistent Cloudroom chat threads, forks, and node traces |
| `GET /api/credentials` | Env-only credential profiles with live `env_present` flags |
| `POST /api/system/self-check` | In-process DB read/write and integrity, starter-template validation, node registry check, helper scripts, unset key variables of providers and credential profiles, dead letters; each with a `level` and, where there is one, a `fix` |
| `POST /api/run/{slug}` | Run a published workflow |
| `POST /v1/chat/completions` | OpenAI-compatible published chat |
| `POST /v1/responses` | The same in the shape of the OpenAI Responses API |
| `POST /mcp`, `POST /mcp/{slug}` | Published workflows as MCP tools (Streamable HTTP) |
| `GET /api/openapi.json` | OpenAPI 3.1 document of the routes a program uses (`src/openapi.json`) |
| `POST /api/triggers/{id}/listen`, `/api/webhook-tests/{path}` | Listen for one test call on a webhook trigger, also while it is paused, and see what arrived |
| `GET /app/{slug}` | Standalone published runner |
| `POST /api/webhooks/{path}` | Live webhook trigger |
| `GET /api/runs/history` | Run history for replay and diffs |
| `GET /api/runs/{id}/timeline` | Visual replay timeline |
| `GET /api/runs/{id}/agent-steps` | Agent and crew ReAct / tool-call step traces |
| `GET /api/audit` | Workspace audit log with JSON or CSV export |
| `GET /api/runs/{id}/profile` | Canvas execution profiler |
| `POST /api/workflows/preflight` | Workflow preflight health check |
| `POST /api/providers/discover` | Probe local/cloud model endpoints |
| `POST /api/packages/export`, `/inspect`, `/import` | Share workflows as a `.reddington.json` package and map its providers and credentials on import |

Full Studio usage is in [`docs/CONSOLIDATION_STUDIO_GUIDE.md`](docs/CONSOLIDATION_STUDIO_GUIDE.md). What changed is in [`CHANGELOG.md`](CHANGELOG.md); the release checklist, browser audit and measured runtime figures are in [`docs/RELEASE_READINESS.md`](docs/RELEASE_READINESS.md).

## Phase 1–35 Studio consolidation

Phases 1–29 landed schema-26 workflows, 28 Studio node kinds, Chat/Split, published apps, generator, replay, preflight, budgets, live triggers, run diffs, profiler, edge insert, and canvas groups. Phase 30 adds the searchable categorized palette, System Health dashboard, and the Docker/Ollama kit without bumping the workflow schema. Phase 31 adds the `{x}` expression picker, live data mapper preview, dead-letter queue recovery, and error fallback workflows. Phase 32 adds persistent multi-thread Cloudroom chat with canvas node-trace links and env-only credential profiles. Phase 33 adds the visual multi-model Arena with 1-click Apply to Canvas Node, plus workflow test cases and a regression runner. Phase 34 adds the visual Agent Step Trace inspector, workspace audit log, and activity feed. Phase 35 adds the headless `reddington run --workflow` command and the toolbar **Copy CLI** action, and declutters the desktop Studio into a clean N8N-style shell: slim icon rail, single-row header, spacious dotted canvas, on-demand **What happens next?** node drawer, and a 3-pane node editor. Phase 36 adds token-by-token SSE streaming and cancellation for chat, Arena, and `llm` nodes, with live rendering and Stop actions in the Studio.

## License

Apache-2.0 — see [LICENSE](LICENSE) and [NOTICE](NOTICE).
