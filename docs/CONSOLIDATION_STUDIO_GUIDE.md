# Consolidated Studio Guide

This guide describes the Studio on `consolidate/v0.1-editor` after schema 1–26 and Studio phases 1–35 landed, including the visual `{x}` expression picker, dead-letter queue recovery, searchable categorized node palette, System Health dashboard, Docker/Ollama deploy kit, workspace structured data tables, schema-26 `data_table` nodes, N8N canvas group frames, schema-25 `web_extract` readers, schema-24 `cache` TTL nodes, a live canvas execution profiler, schema-23 `notify` outbound alerts, a Notifications Feed, visual run-to-run diffs, workspace files, schema-22 `media` nodes, live webhook and schedule triggers, visual `guardrail` policy and PII filters, live cost and token budget tracking, for-each `loop` nodes, structured JSON Schema output validation, sandboxed Python `code` nodes, canvas sticky notes, human-in-the-loop forms, workflow preflight, the smart model router, and portable workspace bundles. Every capability is available as an N8N-style canvas node and from the Cloudroom-style Chat / Split view. Workflows stay on schema-26.

## Launch locally

```sh
cargo run --locked
```

Open **http://127.0.0.1:3217**. The process serves the Studio UI, REST API, and a local worker. SQLite defaults to `.reddington/workflows.sqlite`.

| Variable | Purpose |
|---|---|
| `REDDINGTON_ADDR` | Bind address. Loopback only, unless `REDDINGTON_CONTAINER=1` for Docker. |
| `REDDINGTON_DB` | SQLite path |
| `REDDINGTON_DATA_DIR` | Data directory used when `REDDINGTON_DB` is unset |
| `REDDINGTON_LLAMA_PORT` | Optional local llama.cpp port for `llama-local` |
| `OLLAMA_BASE_URL` | Optional Ollama origin for Discover Models |

### Docker and optional Ollama

```sh
docker compose up --build
docker compose --profile local-ai up --build
```

The image serves Studio on port `3217` and stores SQLite plus workspace files on the `/data` volume. `.env.example` lists optional env var names with empty values.

The development server assumes a single trusted local operator unless identity is configured.

Studio views:

- **Canvas** — N8N-style graph, palette, inspector, minimap
- **Split** — canvas plus Chat / command panel
- **Chat** — Cloudroom-style prompt, plan preview, comparison cards, Side Chat

Every capability stays visually navigable on the canvas and usable from Chat / Split.

## Command Palette

`Cmd+K` / `Ctrl+K` (or the compact **Search** button) opens a keyboard-driven palette across the consolidated Studio:

- **Actions** — Run Live, Run Plan Preview, Auto-Layout, Fit to View, Undo / Redo, Switch View, Approvals Inbox, Side Chat, Discover Models, Open Analytics Dashboard, Open Triggers & Run History, Register Active Workflow Triggers, Open Notifications Feed, Compare Recent Runs, Toggle Execution Profiler, Open Workspace Cache, Open Data Tables, Open Version History, Open Prompt Library, Open Eval Suites, Open Variables, Open Knowledge Base, Open Workspace Files, Publish Current Workflow, Open Published Apps, Generate Workflow from Prompt, Run Workflow Preflight Check, Open System Health Dashboard, Replay Last Run, Pin Selected Node Output, Unpin All Nodes, Export / Import Workflow JSON, Export Bundle, Import Bundle, Add Sticky Note, Add Canvas Group Frame
- **Add Nodes** — insert any catalog node, including `trigger`, `memory`, `llm`, `agent`, `compare`, `http`, `transform`, `knowledge`, `crew`, `router`, `human_input`, `code`, `loop`, `guardrail`, `media`, `notify`, `cache`, `web_extract`, `data_table`, `switch`, `subworkflow`, `checkpoint`, `set`, `condition`, `wait`, `join`, `batch`, and `mcp_pure`. **Insert Knowledge Node** adds a schema-15 knowledge step. **Insert Crew Node** adds a schema-16 crew step. **Insert Router Node** adds a schema-17 router step. **Insert Human Input Node** adds a schema-18 human-in-the-loop form. **Insert Code Node** adds a schema-19 sandboxed Python step. **Insert Loop Node** adds a schema-20 for-each / map-over-items step. **Insert Guardrail Node** adds a schema-21 policy and PII filter. **Insert Media Node** adds a schema-22 document and vision extractor. **Insert Notify Node** adds a schema-23 outbound alert. **Insert Cache Node** adds a schema-24 TTL cache step. **Add Web Extract Node** adds a schema-25 web reader. **Insert Data Table Node** adds a schema-26 structured table step. Hover a canvas wire and click **+** to open **Quick Insert Node** and splice a step between two nodes.
- **Navigate** — filter providers (`standard` / `abliterated`, `local` / `cloud`), agents, skills, prompts, eval suites, MCP connectors, routines, checkpoints, templates, and workspaces

Use `ArrowUp` / `ArrowDown` / `Enter` / `Escape`. Palette shortcuts do not steal typing from other inputs or textareas.

## Searchable categorized node palette

The canvas **Search Nodes** field filters the 28 Studio node kinds. Press `/` to focus it when you are not typing in another field. Category pills: **All**, **Triggers & I/O** (`trigger`, `media`, `web_extract`, `http`, `mcp_pure`, `notify`), **AI & Agents** (`llm`, `agent`, `crew`, `router`, `compare`), **Data & Memory** (`data_table`, `knowledge`, `memory`, `cache`, `set`, `transform`, `code`), **Flow & Control** (`condition`, `switch`, `loop`, `wait`, `join`, `batch`, `subworkflow`), **Safety & Ops** (`guardrail`, `checkpoint`, `human_input`). Each button keeps its `data-kind` and shows a one-line subtitle plus a tooltip of key outputs.

## System Health and readiness

The Studio header **System Status** pill (`● Healthy • 28 Nodes`) and `Cmd/Ctrl+K` **Open System Health Dashboard** open live runtime, SQLite, and provider stats. **Run Self-Check** calls `POST /api/system/self-check`.

`GET /api/system/health` is read-only and non-secret. It returns `status`, `schema_version: 26`, `studio_phase: 30`, sorted `node_kinds`, `templates_count`, provider class/locality counts, database counts, and runtime (`python_version`, `rust_binary_present`, `scheduler_active`). Environment reporting lists names and `configured: true/false` only.

## Schema 1–26 node catalog

Workflows stay backward compatible. Saving a newer node bumps `schema_version`; older revisions keep their original schema.

| Schema | Nodes |
|---|---|
| 1 | Manual trigger, Set fields |
| 2 | MCP preview (`mcp_pure`) |
| 3 | Condition (`true` / `false` ports) |
| 4 | Timed wait |
| 5 | Join with named inputs |
| 6 | Batch |
| 7 | LLM model |
| 8 | Agent |
| 9 | Trigger (manual / schedule / webhook), Memory |
| 10 | Checkpoint |
| 11 | Switch, Subworkflow, MCP tool |
| 12 | Per-node `retry` and `on_error` (`fail`, `continue`, `route_error`) |
| 13 | Compare / Arena |
| 14 | HTTP request, Transform |
| 15 | Knowledge (`search` / `ingest`) |
| 16 | Crew (`sequential` / `parallel_merge` / `debate`) |
| 17 | Router (`fallback_chain` / `content_route` / `local_first`) |
| 18 | Human input (`human_input` form and approval gate) |
| 19 | Sandboxed Python `code` node and canvas sticky-note `annotations` |
| 20 | For-each `loop` node and structured JSON `output_schema` on `llm` / `agent` / `router` |
| 21 | Policy and PII `guardrail` node |
| 22 | Document and vision `media` node |
| 23 | Outbound `notify` alert node |
| 24 | SQLite TTL `cache` node |
| 25 | Visual `web_extract` web reader and scraper node |
| 26 | Workspace `data_table` nodes and canvas group frames |

### Full schema-26 node catalog

| Node | Role | Key outputs |
|---|---|---|
| `trigger` | Manual, schedule, or webhook start | trigger context |
| `media` | Document, table, and vision extract | `text`, `records` |
| `web_extract` | URL or inline HTML reader | `markdown`, `links`, `title` |
| `http` | HTTP request with env-only auth | status, body |
| `mcp_pure` | Pure MCP fixture preview | catalog preview |
| `notify` | In-app or outbound alert | delivery receipt |
| `llm` | Registered provider call | `reply` |
| `agent` | Agent profile delegation | `reply`, traces |
| `crew` | Sequential, parallel, or debate team | crew replies |
| `router` | Standard/abliterated and local/cloud routing | `reply` |
| `compare` | Multi-candidate arena | cards, winner |
| `data_table` | Workspace table insert/upsert/query/count/delete | `rows`, `count` |
| `knowledge` | Search or ingest documents | hits, doc id |
| `memory` | Workspace notes | note or matches |
| `cache` | SQLite TTL cache | hit/miss/stored value |
| `set` | Write JSON fields | updated payload |
| `transform` | Pick, rename, filter, merge; sort, limit, dedupe, summarize, split out (schema 27) | transformed object |
| `code` | Sandboxed Python | `result`, stdout |
| `condition` | True / false branch | chosen port |
| `switch` | Named branch routing | chosen branch |
| `loop` | For-each / map | collected results |
| `wait` | Timed pause | same payload |
| `join` | Named fan-in | joined fields |
| `batch` | Chunk an array | batch slices |
| `subworkflow` | Invoke another workflow | child result |
| `guardrail` | Policy and PII filter | redacted text or flags |
| `checkpoint` | Session snapshot | checkpoint id |
| `human_input` | Form and approval gate | submitted fields |

Schema 1–13 documents remain valid. HTTP and transform nodes require schema 14. Schema 1–14 documents remain valid. Knowledge nodes require schema 15. Schema 1–15 documents remain valid. Crew nodes require schema 16. Schema 1–16 documents remain valid. Router nodes require schema 17. Schema 1–17 documents remain valid. Human input nodes require schema 18. Schema 1–18 documents remain valid. Code nodes and sticky notes require schema 19. Schema 1–19 documents remain valid. Loop nodes and `output_schema` require schema 20. Schema 1–20 documents remain valid. Guardrail nodes require schema 21. Schema 1–21 documents remain valid. Media nodes require schema 22. Schema 1–22 documents remain valid. Notify nodes require schema 23. Schema 1–23 documents remain valid. Cache nodes require schema 24. Schema 1–24 documents remain valid. Web extract nodes require schema 25. Schema 1–25 documents remain valid. Data table nodes and canvas group frames require schema 26.

## Provider registry and secret hygiene

Register local and cloud providers as `standard` or `abliterated`. Bindings store `provider_id` and optional `model_id`. Optional `input_cost_per_1m` and `output_cost_per_1m` USD rates default to `0.0`, so local Ollama / llama.cpp runs show `$0.00`. Secrets are referenced only through `api_key_env` (an environment variable name). Raw keys, `sk-` material, and `Authorization` headers are rejected or redacted in plans, telemetry, comparison summaries, and exports.

Built-in provider: `llama-local` (`standard`, local).

## Model auto-discovery

`POST /api/providers/discover` probes a user-supplied base URL, or common local defaults when `scan_local` is true: Ollama `127.0.0.1:11434`, llama.cpp `127.0.0.1:8080`, LM Studio `127.0.0.1:1234`, and vLLM `127.0.0.1:8000`. The probe uses tight timeouts and accepts `api_key_env` only.

Supported listings: OpenAI-compatible `GET /v1/models`, Ollama `GET /api/tags`, and llama.cpp `GET /props` plus `/v1/models`. Each model returns an inferred runtime (`ollama`, `llama.cpp`, `openai_compat`), locality (`local` / `cloud`), and a heuristic safety tag (`abliterated` when the model ID contains `abliterated`, `uncensored`, `heretic`, `dolphin`, or `lorablated`; otherwise `standard`). Tags stay editable before import.

`POST /api/providers/discover/import` registers selected models into the Provider Registry and skips entries that already share the same base URL and model ID.

The Visual Explorer **AIs** tab and `Cmd/Ctrl+K` open **Discover Models**. LLM, agent, and compare inspectors list live registered providers with `standard` / `abliterated` and `local` / `cloud` badges.

## Analytics dashboard

`GET /api/analytics/summary?workspace_id=...` aggregates persisted run history, node telemetry, approval counts, and Arena winner statistics for the active workspace: totals, success rate, average and p95 duration, per-provider / per-model usage, per-node-kind breakdowns, and the last 20 runs.

Open the Explorer **Analytics** tab or the command palette action **Open Analytics Dashboard**. Recent runs jump back to the N8N canvas for inspection.

The same drawer includes **Costs & Budget**. `GET /api/analytics/costs?workspace_id=...` returns total tokens, USD spend, local `$0` run count, breakdowns by provider, model class (`standard` / `abliterated`), and locality (`local` / `cloud`), plus budget status `ok` / `warn` / `exceeded`. `GET` / `PUT /api/workspaces/{id}/budget` stores `monthly_limit_usd` and `warn_at_pct`. The Analytics drawer shows a progress bar, Local vs Cloud breakdown, and an inline budget editor.

## Permission modes

Workflow and node modes: `manual`, `auto`, `plan`, `full_access`.

- `auto` — mutating steps wait in the Approvals Inbox
- `manual` — external and mutating steps wait
- `plan` — dry-run preview; the workflow is not executed. Node-level `plan` still records planned outputs, including resolved compare candidates, model classes, and permission gates, without side effects
- `full_access` — no approval gates

## Routines, memory, teleport, Side Chat

Profile routines schedule or webhook-trigger workflows. Memory nodes read, write, and search workspace-scoped notes. Checkpoints save a session snapshot; teleport restores a checkpoint onto a provider, agent, or model class. Side Chat stays isolated from the main run and can promote a note to memory or the main thread.

## Skills and MCP

Publish skills, bind them to LLM / agent nodes, and register MCP connectors (`http`, `stdio`, `builtin`). MCP tool nodes honor approval and plan dry-run. Connector secrets use `api_key_env` only.

## Templates, telemetry, export

Templates gallery includes Hybrid Standard + Abliterated Router, Autonomous Research Routine, Resilient Subworkflow Pipeline, and **Model Arena: Standard vs Abliterated**. Run overlay and `/api/runs/{id}/telemetry` report per-node status, latency, retries, provider, and model class. Export / import keeps env references and rejects raw secrets.

## Live events, Approvals Inbox, workspaces

`GET /api/runs/{id}/events` with `Accept: text/event-stream` streams redacted live events. The Approvals Inbox lists pending gates and can Approve & Resume or Deny. Workspaces isolate workflows, memory, routines, checkpoints, and Side Chat; `default` preserves existing resources.

## Model Compare Arena

A schema-13 `compare` node fans the same prompt across two or more registered providers or agent profiles.

Strategies:

- `all` — return every candidate side by side
- `fastest` — succeed with the lowest-latency successful candidate
- `first_ok` — succeed with the first successful candidate
- `manual_pick` — return every candidate and wait for **Pick Winner**

Each run persists candidate provider / agent id, model class, `latency_ms`, status, redacted output summary, and optional winner. Record a pick with:

```http
POST /api/runs/{id}/comparisons/{node_id}/winner
{"candidate_id":"abliterated"}
```

List results with `GET /api/runs/{id}/comparisons`.

Canvas badges show candidate count, `standard` / `abliterated` mix, and strategy. Inspector and Split / Chat render side-by-side comparison cards with latency pills, model-class badges, and **Pick Winner**.

## Canvas ergonomics

- **Auto-Layout** — left-to-right topological placement
- **Fit to view** / **Reset view** — frame the graph or restore 100% zoom
- **Minimap** — bottom-right overview; click to pan
- **Undo / Redo** — toolbar buttons and `Ctrl+Z` / `Ctrl+Shift+Z` for add, delete, move, connect, layout, and inspector edits

## Version history, diff, and rollback

Every workflow save writes an immutable `workflow_versions` snapshot (`workflow_id`, `workspace_id`, `version`, `note`, `graph_json`, `node_count`, `edge_count`, `created_at`). Optional `version_note` is stored with the snapshot.

- `GET /api/workflows/{id}/versions` — newest-first metadata
- `GET /api/workflows/{id}/versions/{version}/diff?compare_to={other_version|current}` — `added_nodes`, `removed_nodes`, `modified_nodes`, `added_edges`, `removed_edges`
- `POST /api/workflows/{id}/versions/{version}/restore` — restores that graph and records a new revision noted `Restored from vN`

Open **Version History** from the Studio topbar, the Workflow Explorer **History** button, or `Cmd/Ctrl+K` → **Open Version History**. The drawer lists revisions, shows inline node/edge diff badges, and restores onto the N8N canvas in one click.

## Node output pinning

Nodes may carry optional `pin_enabled` (default `false`) and `pinned_output`. Schema 1–14 graphs stay valid. When pinning is enabled, live execution skips the node's LLM, agent, HTTP, or other work and emits the mock payload downstream. Run telemetry and SSE node events include `pinned: true` and `duration_ms: 0`. Plan preview steps also set `pinned: true`. Raw secrets cannot be pinned.

The canvas shows a **PIN** badge. The Node Inspector offers **Pin Last Output**, an editable JSON payload, and **Unpin**. Split / Chat traces label pinned steps. `Cmd/Ctrl+K` includes **Pin Selected Node Output** and **Unpin All Nodes**.

## Prompt library

Workspace-scoped templates live in `prompt_templates` (`id`, `workspace_id`, `name`, `description`, `system_prompt`, `user_template`, `variables_json`, `tags_json`, `recommended_profile`, `version`, `created_at`, `updated_at`). Starter templates include **Structured Code Reviewer**, **Uncensored Brainstorm / Red-Team**, and **JSON Data Extractor**.

- `GET /api/prompts?workspace_id=...`
- `POST /api/prompts`
- `PUT /api/prompts/{id}`
- `DELETE /api/prompts/{id}`
- `POST /api/prompts/{id}/render` — substitutes `{{variable}}` placeholders and reports `missing_variables`

Open the Explorer **Prompts** tab, the Chat / Split **Prompts** button, or `Cmd/Ctrl+K` → **Open Prompt Library**. LLM, agent, and compare inspectors include a **Prompt Picker** that inserts the template into the node prompt or system prompt.

## Evaluation suites

Suites persist in `eval_suites` and runs in `eval_runs`. Each case carries `id`, `name`, `variables` or `input`, and assertions `contains`, `not_contains`, `regex`, `json_valid`, and `max_latency_ms`.

- `GET /api/evals/suites?workspace_id=...`, `POST /api/evals/suites`, `DELETE /api/evals/suites/{id}`
- `POST /api/evals/suites/{id}/run` — executes every case against the selected providers, scores assertions, and stores per-provider pass rate, average latency, and redacted outputs
- `GET /api/evals/runs?suite_id=...&workspace_id=...`, `GET /api/evals/runs/{run_id}`

Open the Explorer **Evals** tab, the Chat / Split **Evals** button, or `Cmd/Ctrl+K` → **Open Eval Suites**. The drawer lists target providers with `standard` / `abliterated` and `local` / `cloud` badges, runs the suite, and shows a side-by-side Evaluation Matrix. Click a green or red cell to inspect output and failed assertions.

## HTTP request and transform nodes

Schema-14 `http` nodes call an HTTP endpoint. Config fields: `method` (`GET` / `POST` / `PUT` / `PATCH` / `DELETE`), `url` (supports `{{vars.KEY}}` and `{{input.*}}`), non-secret `headers`, `query_params`, `body_json` or `body_text`, optional `auth_env_var`, `timeout_ms`, and `allow_private_hosts` (default `false`). Raw bearer tokens and `Authorization` headers are rejected. Live output is `{ status, ok, headers_subset, body_json_or_text, duration_ms }`. Authorization values are redacted in telemetry and SSE.

`plan` mode resolves method and URL and returns a preview with zero network calls. `manual` mode waits for approval before mutating methods `POST` / `PUT` / `PATCH` / `DELETE`. Pinning skips the request and emits the mock payload.

Schema-14 `transform` nodes reshape JSON with `pick`, `rename`, `template`, `filter_array`, and `merge`. They honor plan preview, pinning, and canvas telemetry.

## Workspace variables and secret env-var status

Non-secret values live in `workspace_variables` and interpolate as `{{vars.KEY}}` in HTTP, transform, LLM, agent, and compare nodes.

- `GET /api/variables?workspace_id=...`, `POST /api/variables`, `PUT /api/variables/{id}`, `DELETE /api/variables/{id}`
- `GET /api/variables/env-status?workspace_id=...` reports `{ name, is_set, used_by }` for provider, MCP, and HTTP env refs. Values are never returned.

Open the Explorer **Variables** tab, the Chat / Split **Variables** button, or `Cmd/Ctrl+K` → **Open Variables**.

## Workspace knowledge base and RAG

Workspace documents live in `knowledge_documents` and `knowledge_chunks`. Ingest redacts secret material, splits content into ~600–800 character paragraph / sliding-window chunks with overlap, and indexes them with SQLite FTS5 BM25 when available, otherwise a deterministic tokenized BM25 fallback.

- `GET /api/knowledge/documents?workspace_id=...`
- `POST /api/knowledge/documents` — `title`, `content`, optional `tags` and `source_type`
- `DELETE /api/knowledge/documents/{id}`
- `POST /api/knowledge/search` — `workspace_id`, `query`, optional `top_k` and `tag`; returns ranked `chunks` with `score`, `document_id`, `document_title`, `snippet`, plus combined `context_text`

Schema-15 `knowledge` nodes support `search` (interpolates `query` with `{{input.*}}` / `{{vars.*}}` and outputs `{ query, count, chunks, context_text }`) and `ingest` (`title`, `content_template`, `tags`). Search is a safe read. Ingest is mutating: `manual` waits for approval, and `plan` returns a preview without writing SQLite. Pinning, retry / `on_error`, and canvas telemetry apply.

Open the Explorer **Knowledge** tab to paste or upload `.md` / `.txt` documents, inspect tag chips and chunk counts, delete documents, and run the live search tester. Split / Chat shows RAG citation cards with document titles and scores. The Templates gallery includes **RAG Q&A: Knowledge → Compare Arena**. `Cmd/Ctrl+K` includes **Open Knowledge Base** and **Insert Knowledge Node**.

## Published workflow APIs and runner apps

Saved workflows can be published as workspace-scoped apps in `published_apps` (`id`, `workflow_id`, `workspace_id`, unique kebab-case `slug`, `title`, `description`, `mode` `chat` / `form`, `input_schema_json`, optional `auth_env_var`, `enabled`, `invocation_count`, `last_invoked_at`, timestamps). `auth_env_var` stores only an environment variable name. Raw tokens and secrets are rejected and never returned.

- `GET /api/published?workspace_id=...`
- `POST /api/workflows/{id}/publish` — create or update the published app
- `DELETE /api/workflows/{id}/publish` — unpublish / disable
- `POST /api/run/{slug}` — invoke with JSON or `{ prompt / input }`; optional `Authorization: Bearer <env>` when `auth_env_var` is set; returns `{ ok, slug, run_id, status, output, duration_ms }`
- `POST /v1/chat/completions` — OpenAI-compatible chat with `model: "reddington/{slug}"` (or `{slug}`) and `messages`; returns a `chat.completion` object plus `reddington_run_id`
- `GET /v1/models` — lists enabled published workflows as `{ id: "reddington/{slug}", object: "model", owned_by: "reddington" }`
- `GET /app/{slug}` — standalone dark-theme runner (Chat or Form) backed by `POST /api/run/{slug}`

Open **Publish** in the Studio topbar or Chat / Split, the Explorer **Published** tab, or `Cmd/Ctrl+K` → **Publish Current Workflow** / **Open Published Apps**.

## AI workflow generator

`POST /api/workflows/generate` accepts `{ workspace_id, prompt, provider_id?, current_graph?, mode: "replace" | "patch" }` and returns a schema-18 graph, schema 19 when a `code` node is synthesized, schema 20 when a `loop` node is synthesized, or schema 21 when a `guardrail` node is synthesized, with `nodes`, `edges`, positions, `summary`, and `source` (`provider` or `planner`).

When `provider_id` is supplied and reachable, Studio asks that provider for structured JSON and validates it against schema-18 / schema-19 rules. If the provider is missing, unreachable, or returns an invalid graph, the deterministic offline PT/EN planner runs instead. The planner recognizes combinations of trigger, knowledge / RAG / pesquisa, HTTP / API / webhook, transform / JSON / filtrar, switch / condition / rotear, LLM / agent / compare / arena / standard vs abliterated, crew / equipe / time de agentes / debate / crítico / red team, router / fallback / recusa / local primeiro, human input / revisão humana / aprovação humana / formulário / revisar antes, code / código / script / python / calcular / parser, loop / para cada item / iterar / processar lista / lote / batch, guardrail / pii / mascarar / filtrar / política / privacidade, memory / memória, and checkpoint / ponto de controle, and auto-binds registered `standard` and `abliterated` providers.

Open **Generate Workflow** in the topbar, Chat / Split **Generate**, `Cmd/Ctrl+K` → **Generate Workflow from Prompt**, or type `/generate <description>` in Chat. The modal shows the node summary and preview badges, then **Apply to Canvas** records Undo/Redo and keeps the auto-layout.

## Visual execution replay

`GET /api/runs/{id}/timeline` returns chronological steps: `step_index`, `node_id`, `node_kind`, `status`, `duration_ms`, `pinned`, `retries`, `input_preview`, `output_preview`, `error`, `started_at`, `completed_at`, `prompt_tokens`, `completion_tokens`, and `estimated_cost_usd`. Crew steps also include the structured `transcript`, `crew_mode`, and `final_output`. Secret material is redacted in previews.

Open the bottom **Replay Scrubber** from Run History, Analytics recent runs, Split / Chat **Replay**, or `Cmd/Ctrl+K` → **Replay Last Run**. Use **Prev**, **Play / Pause**, **Next**, and the step slider. The canvas highlights the active node and dims completed versus upcoming nodes. **Pin Step Output** writes that historical payload onto the node for downstream testing.

## Visual multi-agent crew

A schema-16 `crew` node orchestrates an ordered team. Config fields: `mode` (`sequential`, `parallel_merge`, or `debate`), `members` (`id`, `name`, `role`, `provider_id`, `system_prompt`, optional `skill_id`), `task_prompt` (`{{input}}`, `{{vars.*}}`, and upstream outputs), and `rounds` (`1..=3`, default `2`, used in debate).

- `sequential` — each member receives the original input plus the previous member output
- `parallel_merge` — members run in parallel on the input, then a synthesizer / lead merges the handoffs
- `debate` — members open, exchange `rounds` of critique and rebuttal, then synthesize

Plan mode returns a deterministic crew execution plan with no network calls. Pinning, retry / `on_error`, permission modes, and secret redaction apply. Unreachable providers record structured error turns and still emit `transcript`, `final_output`, `mode`, `members_ran`, and `handoffs`. Live SSE emits `step.crew_handoff` events for each member turn.

The canvas card shows a mode badge (`SEQUENTIAL` / `PARALLEL` / `DEBATE`) and member role chips. The Inspector edits mode, rounds, task prompt, and the member list with the Model Picker (`standard` / `abliterated`, `local` / `cloud`). Run Output, Split / Chat, and the Replay Scrubber render the Team Transcript / Handoff Viewer. The Templates gallery includes **Multi-Agent Research & Critique Crew**. `Cmd/Ctrl+K` includes **Insert Crew Node** and **Add Crew**.

## Smart model router

A schema-17 `router` node chooses a provider at runtime. Config fields: `strategy` (`fallback_chain`, `content_route`, or `local_first`), ordered `provider_chain`, `fallback_on_refusal`, optional `default_provider_id`, `prompt`, and content-route `rules` (`match_type` `contains` / `regex`, `pattern`, `provider_id`, `label`).

- `fallback_chain` — tries `provider_chain` in order. Provider error or timeout fails over to the next provider. When `fallback_on_refusal` is true, a refusal on a `standard` model also fails over, typically to an `abliterated` local or cloud model.
- `content_route` — evaluates ordered rules against the rendered prompt and routes to the first match, otherwise `default_provider_id` or `provider_chain[0]`.
- `local_first` — prefers `local` providers in `provider_chain` and escalates to `cloud` providers on failure.

Live output is `{ routed_to, strategy, attempts: [{ provider_id, model_class, status, duration_ms, fallback_reason }], output }`. Plan mode records planned attempts with no provider calls. Pinning, retry / `on_error`, permission modes, secret redaction, SSE `step.router_attempt` events, and `GET /api/runs/{id}/timeline` apply.

The canvas card shows a strategy badge (`FALLBACK` / `CONTENT ROUTE` / `LOCAL→CLOUD`) and ordered provider-chain chips. The Inspector edits strategy, refusal fallback, the Model Picker chain, and content-route rules. The Templates gallery includes **Smart Standard→Abliterated Fallback Router**. `Cmd/Ctrl+K` includes **Insert Router Node** and **Add Router**. Offline generate synthesizes a router when the prompt mentions fallback, router, rotear modelos, recusa, or local primeiro.

## Workspace portable bundles

`GET /api/workspaces/{id}/bundle` exports `bundle_version: 1` with `exported_at`, `workspace`, `providers`, `workflows`, `prompt_templates`, `variables`, `skills`, `mcp_connectors`, `eval_suites`, and `knowledge_documents`. Raw API keys, tokens, and env values are never exported — only `api_key_env` / `auth_env_var` names and non-secret metadata.

`POST /api/workspaces/{id}/bundle/import` accepts `{ bundle, mode: "skip_existing" | "overwrite", dry_run }` and returns `{ created, skipped, updated, warnings }`. Dry-run validates the bundle and reports counts without writing.

Open **Export Bundle** / **Import Bundle** from the Workspace Switcher topbar, Chat / Split, or `Cmd/Ctrl+K`. Import accepts a file upload or pasted JSON, shows a dry-run preview, and applies the selected mode in one click. Downloads use the `.reddington.json` suffix.

## Human-in-the-loop form and approval gate

A schema-18 `human_input` node pauses a live run until an operator submits a form. Config fields: `title`, `instructions` (`{{input}}`, `{{vars.*}}`, and upstream outputs), `fields` (`key`, `label`, `field_type` `text` / `textarea` / `select` / `boolean`, and since Phase 174 `number` / `date` / `email`, `required`, `default_value`, `options` for select), `require_decision` (Approve / Reject / Submit), and `on_reject` (`continue` or `cancel`).

Pending work lives in SQLite `human_tasks`. The paused run and step use `waiting_human`.

- `GET /api/human-tasks?workspace_id=...&status=pending`
- `POST /api/human-tasks/{id}/respond` — `{ decision: "approve" | "reject" | "submit", values, comment }` resumes the run and passes `{ decision, values, comment, responded_at }` downstream, or cancels the run when reject is configured to cancel

`plan` dry-run returns a deterministic form schema preview and does not pause. `pin_enabled` / `pinned_output` skip the pause. Secret material is redacted in task payloads, SSE, and `GET /api/runs/{id}/timeline`.

The canvas card shows field count and a **WAITING** badge while a run is paused. Click the pulsing node, open the Approvals / Inbox drawer, or use Split / Chat to fill the Human Input Form Card. The Templates gallery includes **Human-Reviewed AI Draft & Publish**. `Cmd/Ctrl+K` includes **Insert Human Input Node**. Offline generate synthesizes a `human_input` node when the prompt mentions revisão humana, aprovação humana, formulário, human input, or revisar antes.

## Workflow preflight health checker

`POST /api/workflows/preflight` accepts `{ workspace_id, graph }` and returns `{ ok, summary: { pass, warn, fail }, checks: [{ severity, code, node_id, message, remediation }] }`.

Checks cover:

- referenced `provider_id`s on `llm`, `agent`, `compare`, `crew`, and `router` nodes, plus `api_key_env` presence (`Set` vs `Missing`) without returning secret values
- HTTP `auth_env_var` presence (`Set` vs `Missing`)
- every `{{vars.<name>}}` template reference against `workspace_variables`
- graph topology (cycles, missing edges / orphans, empty crew members, empty router chain, empty `human_input` fields)

Open **Preflight** in the Studio topbar or `Cmd/Ctrl+K` → **Run Workflow Preflight Check**. The Preflight Health Modal shows Pass / Warn / Fail badges and **Jump to Node**, which selects and centers the problematic node on the N8N canvas. Schema-19 `code` nodes are AST-validated during preflight so blocked imports, dunder traversal, and dangerous calls fail before a live run.

## Sandboxed Python code node

A schema-19 `code` node runs a restricted Python snippet. Config fields: `language` (`python`), `script`, and `timeout_ms` (default `2000`, max `5000`).

The engine AST-validates the script before execution:

- imports are limited to `json`, `math`, `re`, `datetime`, `statistics`, `collections`, and `itertools`
- dunder attribute traversal (`__class__`, `__subclasses__`, `__globals__`, `__builtins__`, and similar) is blocked
- dangerous calls (`open`, `eval`, `exec`, `compile`, `__import__`, `getattr`, `setattr`, `delattr`, `globals`, `locals`, `vars`, `input`, `breakpoint`) are blocked

The snippet receives read-only `input` (upstream payload) and `vars` (non-secret workspace variables), plus pre-imported `json`, `math`, `re`, and `datetime`. The script must assign `result` or define `run(input, vars)`. Live output keeps upstream fields and adds `result`, `kind: "code"`, and `duration_ms`. Output is size-capped and secret-redacted.

`plan` dry-run AST-validates and returns a deterministic preview without executing. `pin_enabled` / `pinned_output`, `retry`, `on_error`, SSE events, and `GET /api/runs/{id}/timeline` apply.

`POST /api/nodes/code/test` runs **Test Snippet** against sample JSON and returns live output, timing, or the exact AST / runtime error.

The canvas card shows a compact Python preview badge. The Inspector is a monospace editor with sample input JSON, **Test Snippet**, and a live result pane. The Templates gallery includes **Data Pipeline: Code Transform → Smart Router**. `Cmd/Ctrl+K` includes **Insert Code Node**. Offline generate synthesizes a `code` node when the prompt mentions código, script, python, calcular, or parser.

## Canvas sticky notes

Schema-19 workflows may store optional `annotations`: `{ id, kind: "sticky", title, body, color: "amber" | "blue" | "purple" | "emerald", x, y, width, height }`. Graphs without `annotations` stay valid.

Sticky notes render behind nodes, follow zoom / pan, and support drag-to-move, a color picker, inline title / body edit, and delete. They participate in Undo / Redo, Workflow JSON Export / Import, Version History diff / restore, and Workspace Bundles.

Add a note from the canvas toolbar **+ Note** or `Cmd/Ctrl+K` → **Add Sticky Note**.

## Visual for-each loop

A schema-20 `loop` node maps over items in an upstream JSON array. Config fields: `items_path` (dot-path such as `items`, `results`, or `chunks`; empty uses `items` or the single array field on the payload), optional `fallback_items` for standalone tests, `item_var` (default `item`, plus `{{index}}` and `{{total}}`), `mode` (`sequential` or `parallel`), `max_iterations` (default `25`, hard cap `100`), `action_kind` (`template`, sandboxed `code`, `llm`, or `router`), and `continue_on_error`.

Live output is `{ items_total, processed, succeeded, failed, truncated, results: [{ index, status, output, error, duration_ms }] }`. Plan dry-run records planned item results with no provider calls. Pinning, retry / `on_error`, secret redaction, SSE `step.loop_item` events, `GET /api/runs/{id}/timeline`, and `POST /api/workflows/preflight` apply.

The canvas card shows `FOR-EACH · SEQ · MAX 25` chips. The Inspector edits items path, mode, cap, action kind, and the template / code / provider picker with `standard` / `abliterated` badges. The Templates gallery includes **Batch Item Classifier & Summarizer Loop**. `Cmd/Ctrl+K` includes **Insert Loop Node**. Offline generate synthesizes a `loop` node when the prompt mentions para cada item, loop, iterar, processar lista, lote, or batch.

## Structured JSON Schema output validator

`llm`, `agent`, and `router` nodes may carry optional `output_schema` plus `repair_on_invalid`. The schema is either a field-to-type map (`"string" | "number" | "boolean" | "array" | "object"`) or a JSON Schema object `{ type: "object", required: [...], properties: {...} }`.

The shared validator extracts JSON from raw or markdown-fenced output, checks required keys and types, and attaches `{ schema_valid, parsed_json, validation_errors }` to the step output. When `repair_on_invalid` is true, a live provider call retries once with a targeted JSON-repair prompt. `POST /api/workflows/preflight` flags malformed schemas before execution.

The Inspector shows a **Structured JSON Output Schema** editor and repair toggle. Run Output and the Replay Scrubber show `JSON ✓` / `JSON ✗` badges. Replay step cards also show a token/cost pill.

## Visual guardrail policy and PII filter

A schema-21 `guardrail` node lets the operator own input and output policy even when a workflow later calls `abliterated` local or cloud models. Config fields: `redact_pii` (emails, phone numbers, CPF/SSN-like IDs, credit-card-like numbers, and API key/token patterns), `blocked_patterns`, `required_patterns`, optional `max_length`, and `action` (`redact`, `flag`, or `block`).

- `redact` sanitizes matches (`[REDACTED_EMAIL]`, `[REDACTED_ID]`, `[REDACTED_CARD]`, `[REDACTED_SECRET]`, `[REDACTED_PHONE]`) and continues
- `flag` passes the original payload through with `flagged: true` and `violations: [...]` for downstream `switch` / `router` / `human_input`
- `block` fails the step and honors `retry` / `on_error`

`POST /api/nodes/guardrail/test` dry-runs the current Inspector policy against sample text. Plan mode, pinning, SSE, `GET /api/runs/{id}/timeline`, and `POST /api/workflows/preflight` apply. Preflight fails invalid regexes in `blocked_patterns` or `required_patterns`.

The canvas card shows `GUARDRAIL · REDACT · PII` chips. The Inspector edits the PII toggle, pattern lists, action, and **Test Policy** live preview. The Templates gallery includes **PII-Safe Abliterated Pipeline**. `Cmd/Ctrl+K` includes **Insert Guardrail Node**. Offline generate synthesizes a `guardrail` node when the prompt mentions guardrail, pii, mascarar, filtrar, política, or privacidade.

## Live cost and token budget tracker

Each finished step records estimated `prompt_tokens`, `completion_tokens`, and `estimated_cost_usd` in SQLite. Local providers stay at `$0.00`. Cloud cost uses the provider's per-1M token rates. Workspace budgets warn or exceed from the Analytics **Costs & Budget** editor without exposing secret values.

## Live webhook and schedule trigger runtime

Schema-9 `trigger` nodes can be registered as live automations. `POST /api/triggers/sync` stores workspace-scoped `trigger_registrations` for webhook, schedule, and manual starts. Inbound `POST /api/webhooks/{path}` (or `GET` when the node method is GET) looks up the enabled registration, optionally checks `X-Reddington-Secret` or `Authorization: Bearer` against `auth_env_var` / `secret_env`, and runs the workflow with a sanitized webhook context. Paused triggers return 409. Missing or mismatched secrets return 401 and never echo the secret value.

Schedules accept `@every 5m`, `interval:60`, or a 5-field cron expression. `POST /api/triggers/tick` fires due schedules; a lightweight background loop does the same unless `REDDINGTON_TRIGGER_SCHEDULER=off`. `POST /api/triggers/{id}/test` fires a webhook or schedule immediately with a custom JSON payload. `GET /api/runs/history` lists manual, webhook, schedule, and API runs with duration, cost, and node count so **Replay in Canvas** can open the Visual Replay Scrubber.

The Trigger Inspector shows Manual / Webhook / Schedule, a copyable webhook URL and curl snippet, Register / Sync Trigger, Active / Paused, and Test Fire. Canvas cards show `WEBHOOK • LIVE`, `CRON • 5m`, `PAUSED`, or `MANUAL`. The **Triggers** toolbar button opens Triggers & Run History. The Templates gallery includes **Webhook Triage & Smart Router**. `Cmd/Ctrl+K` includes **Open Triggers & Run History** and **Register Active Workflow Triggers**. Offline generate pre-configures the `trigger` node when the prompt mentions webhook, agendado, cron, todo dia, or schedule.

## Workspace files and schema-22 media nodes

The workspace file vault stores uploaded bytes under the SQLite directory with sanitized filenames, a 10 MB cap, and path-traversal rejection. `POST /api/files/upload` accepts JSON `{ workspace_id, filename, mime_type, content_base64 }` or multipart form data, extracts text or table metadata, and returns the file record. `GET /api/files` lists files by workspace and optional `kind`. `GET /api/files/{id}` returns metadata and extracted text; `?include_data_uri=1` adds a vision-ready data URI for images. `GET /api/files/{id}/raw` serves the original bytes. `DELETE /api/files/{id}` removes the row and disk file.

A schema-22 `media` node reads a configured `file_id` or a run attachment (`input.attachments` / `input.file_id`). Modes: `extract_text`, `parse_table`, `vision_payload`, and `ingest_knowledge`. Output is `{ file_id, filename, kind, mime_type, text, records, meta, vision_block, ingested_doc_id }` so downstream `llm`, `agent`, `router`, `crew`, `guardrail`, `loop`, and `code` nodes can consume `{{media.text}}` or parsed `records`. `POST /api/nodes/media/test` dry-runs extraction. When a run or upstream step includes attachments or a `vision_block`, OpenAI-compatible and Ollama chat payloads append extracted document text and, for images, multimodal `image_url` blocks.

The canvas card shows `CSV • 12 rows`, `IMG • Vision`, `DOC • 4.2 KB`, or `NO FILE`. The Inspector has a drag-and-drop upload zone, workspace file picker, mode selector, `max_chars`, optional knowledge collection, and **Test Extract**. The Explorer **Files** tab uploads, previews, copies `file_id`, and deletes. Chat / Split and standalone `/app/{slug}` expose **Attach File**, removable chips, and `attachments: [{ file_id }]`. `POST /api/run/{slug}` accepts the same attachments. The Templates gallery includes **Document & Vision Triage Pipeline**. `Cmd/Ctrl+K` includes **Open Workspace Files** and **Insert Media Node**. Offline generate synthesizes a `media` node when the prompt mentions arquivo, pdf, csv, imagem, vision, or documento.

## Notify alerts, notifications feed, and run diffs

A schema-23 `notify` node formats an outbound alert for `in_app`, `slack`, `discord`, `telegram`, or `webhook`. Title and message support `{{...}}` interpolation. External channels default to `dry_run: true` so Studio can preview Slack Block Kit, Discord embeds, Telegram `chat_id`/`text`, or generic webhook JSON without dispatching. Live delivery reads only environment variable names (`webhook_url_env`, `bot_token_env`) and never stores or returns the secret URL or token. Missing env vars fail with a non-secret error. `POST /api/nodes/notify/test` previews a payload. `GET /api/notifications` lists the feed; `POST /api/notifications/{id}/read` and `POST /api/notifications/read-all` mark items read. Preflight warns when a live external notify node names an unset env var.

The canvas card shows `IN-APP`, `SLACK • DRY`, `DISCORD • LIVE`, or `TELEGRAM`. The Inspector has channel, severity, title, message, env-var credential fields, a Dry Run toggle, and **Test / Preview Payload**. The toolbar **Notifications** bell opens the Notifications Feed. **Triggers & Run History** can select two runs and open **Visual Run Diff** with latency, cost, and per-node `CHANGED` / `UNCHANGED` badges plus **Highlight changed nodes**. `GET /api/runs/compare?run_a=&run_b=` returns the structured comparison. The Templates gallery includes **Alert & Triage Automation**. `Cmd/Ctrl+K` includes **Open Notifications Feed**, **Compare Recent Runs**, and **Insert Notify Node**. Offline generate synthesizes a `notify` node when the prompt mentions slack, discord, telegram, notificar, aviso, alerta, or notify.

## SQLite TTL cache and canvas execution profiler

A schema-24 `cache` node stores workspace-scoped JSON in SQLite table `workspace_cache` with namespace, interpolated `key_template`, optional `value_template`, and `ttl_seconds` (`0` means no expiry). Modes: `get`, `get_or_pass`, `set`, and `invalidate` (`key_template` `*` or empty clears the namespace). Hits increment `hit_count` and return `{ hit: true, status: "hit", cost_usd: 0.0 }`. Misses return `{ hit: false, status: "miss", value: null }`. Templates resolve `{{input.query}}` and `{{trigger.body.topic}}`. `GET /api/cache` lists non-expired entries with hit counts and remaining TTL. `POST /api/nodes/cache/test` dry-runs a cache action from the Inspector. `DELETE /api/cache/{id}` removes one entry. `POST /api/cache/clear` clears a workspace or namespace.

`GET /api/runs/{run_id}/profile` returns total duration, cost, tokens, cache hits/misses, per-node `duration_pct` / `cost_pct`, heat (`fast`, `moderate`, `bottleneck`), and the top 3 bottlenecks. Cache hits classify as `fast`.

The canvas card shows `CACHE • HIT`, `CACHE • MISS`, `CACHE • SET`, or `TTL 1h`. The Inspector has mode, namespace, key/value templates, TTL presets (`5m`, `1h`, `24h`, `No expiry`), and **Preview Cache Action**. The Explorer **Cache** tab and toolbar **Cache** drawer list entries with hit badges, remaining TTL, search, delete, and **Clear Workspace Cache**. The canvas **⏱ Profiler** toggle paints duration pills, cost or `CACHE HIT • $0` pills, heat borders, and a summary bar whose bottleneck chips pan to the slowest node. The Templates gallery includes **Cached Smart AI Pipeline**. `Cmd/Ctrl+K` includes **Toggle Execution Profiler**, **Open Workspace Cache**, and **Insert Cache Node**. Offline generate synthesizes a `cache` node when the prompt mentions cache, memorizar resposta, ttl, profiler, or gargalo.

## Visual web extract reader and edge-click insert

A schema-25 `web_extract` node fetches a URL or reads inline `html_input` and converts HTML into clean Markdown or text with the stdlib `html.parser`. It strips `script`, `style`, `noscript`, `svg`, `nav`, and `footer`, keeps headings, paragraphs, lists, links, and code, and returns `{ ok, url, title, description, markdown, text, headings, links, link_count, char_count, ingested_doc_id }`. Modes: `markdown`, `text`, `links`, `metadata`. Optional `selector` focuses a tag, `.class`, or `#id`. `max_chars` defaults to 12000. `timeout_s` defaults to 12 and is capped at 30. `auto_ingest_knowledge` indexes the title and markdown into the workspace SQLite FTS5 knowledge base under `knowledge_collection` (default `web-research`). SSRF guards block `file://`, loopback, link-local, and RFC1918 hosts unless `REDDINGTON_ALLOW_LOCAL_WEB_EXTRACT=1` is set for local testing. `POST /api/nodes/web_extract/test` dry-runs a config from the Inspector. Preflight warns when a `web_extract` node has neither `url` nor `html_input`.

The canvas card shows `WEB • MD`, `WEB • LINKS`, or `WEB • +KB`. The Inspector has a URL template, inline HTML toggle, mode selector, selector filter, max chars, auto-ingest toggle, collection name, and **Test Extract** with a live title, markdown snippet, and link count. Every canvas wire shows a midpoint **+** on hover or selection. Clicking it opens **Quick Insert Node** with search and categorized pills; picking a node splices it at the midpoint, rewires `A → New → B`, and keeps Undo/Redo. The Templates gallery includes **Web Research & Digest Agent**. `Cmd/Ctrl+K` includes **Add Web Extract Node**. Offline generate synthesizes a `web_extract` node when the prompt mentions scrape, raspar, site, url, página web, pesquisa web, or web_extract.

## Workspace data tables, schema-26 `data_table` nodes, and canvas group frames

Workspace structured tables live in SQLite as JSON rows. `GET /api/tables` lists tables with column definitions and `row_count`. `POST /api/tables` creates a table. `DELETE /api/tables/{id}` removes a table and its rows. `GET /api/tables/{id}/rows` supports `q`, `filter_field`, `filter_value`, `limit`, and `format=json|csv`. `POST /api/tables/{id}/rows` inserts a row. `PATCH` and `DELETE` on `/api/tables/{id}/rows/{row_id}` update or remove a row. Column names are validated identifiers; the store never runs caller-supplied SQL.

A schema-26 `data_table` node looks up a workspace table by `table_name` and runs `insert`, `upsert`, `query`, `count`, or `delete`. `record_template` values support `{{...}}` interpolation. `upsert` and `delete` can key on `key_field`. `auto_create` defaults to true and creates a missing table from the resolved record. `limit` defaults to 50 and is capped at 500. Output is `{ ok, table_id, table_name, operation, row, rows, count }` so downstream `loop`, `llm`, `router`, or `notify` nodes can read `{{crm.rows}}` or `{{crm.count}}`. `POST /api/nodes/data_table/test` dry-runs the Inspector config. Preflight warns when a `data_table` node has an empty `table_name`.

The canvas card shows `TABLE • INSERT`, `TABLE • QUERY`, `TABLE • UPSERT`, `TABLE • COUNT`, or `TABLE • DELETE`. The Inspector has a table name with workspace autocomplete, operation selector, `key_field`, JSON record template, filters, limit, auto-create, and **Preview Table Action** with a live rows/count preview. The Explorer **Tables** tab creates tables, browses row counts, searches a tabular grid, adds or deletes rows inline, and exports CSV or JSON.

Workflow JSON can include optional `groups: [{ id, title, color, x, y, width, height }]`. Frames render behind wires and nodes with an editable title, color swatches (`indigo`, `emerald`, `amber`, `rose`, `slate`), a resize handle, and Delete. Dragging a frame header moves the frame and every node inside its bounds as one Undo/Redo snapshot. **+ Group** and `Cmd/Ctrl+G` wrap the selected node or place a default frame. Groups persist through Undo/Redo, JSON export/import, Version History, and Workspace Bundles.

The Templates gallery includes **Web Research → Data Table CRM** (`trigger` → `web_extract` → `router` → `data_table` upsert → `notify`) with two group frames, **1. Web Ingestion & AI** and **2. Storage & Alerts**. `Cmd/Ctrl+K` includes **Open Data Tables**, **Insert Data Table Node**, and **Add Canvas Group Frame**. Offline generate synthesizes a `data_table` node when the prompt mentions tabela, banco de dados, salvar registros, crm, data_table, or planilha.

## Phase 30 consolidation

Phase 30 keeps schema-26 and adds Studio navigation, readiness, and deploy docs: searchable categorized palette, `GET /api/system/health`, `POST /api/system/self-check`, the header System Status pill, Docker Compose on port `3217` with a `/data` volume, and an optional `local-ai` Ollama profile. Published APIs remain `/api/run/{slug}`, `/v1/chat/completions`, `/app/{slug}`, and `/api/webhooks/{path}`.

## Phase 31 expression picker and dead-letter queue

Phase 31 keeps schema-26. Inspector text fields gain a compact `{x}` **Map Data** button. The picker lists upstream node outputs from pins or the latest run, workspace variables, and trigger/input keys. Inserted tokens use the runtime interpolator syntax: `{{vars.KEY}}`, `{{input.path}}`, `{{trigger.path}}`, `{{node_id.field}}`, and `{{$node.node_id.field}}`. `POST /api/expressions/preview` returns `rendered`, `resolved_tokens`, and `unresolved_tokens`, masking secret-flagged variable values. `GET /api/workflows/{workflow_id}/nodes/{node_id}/upstream-fields` feeds the picker.

Failed manual, webhook, cron, published API, and `/app/{slug}` runs write a SQLite `dlq_entries` row. `GET /api/dlq`, `GET /api/dlq/{id}`, `POST /api/dlq/{id}/replay`, `POST /api/dlq/{id}/dismiss`, and `DELETE /api/dlq/{id}` drive recovery. Replay can retry the full run or resume from the failed node. Workflow JSON accepts optional `error_workflow_id`; a failing run submits that workflow with `{ error, failed_node_id, source_workflow_id, run_id, input }` and a recursion guard. The toolbar **DLQ** drawer and Preflight **Error Fallback Workflow** selector keep recovery on the canvas.

## Phase 32 Cloudroom threads and credential profiles

Phase 32 keeps schema-26. Chat and Split gain a collapsible **Threads** sidebar backed by SQLite `chat_sessions` and `chat_messages`. `GET/POST /api/chat/sessions`, `GET/PATCH/DELETE /api/chat/sessions/{id}`, `POST /api/chat/sessions/{id}/messages`, `POST /api/chat/sessions/{id}/fork`, and `GET /api/chat/sessions/{id}/export?format=markdown|json` persist multi-thread Cloudroom history. Threads can switch mid-conversation between **Workflow** mode and **Direct Model** mode (`standard` / `abliterated`, `local` / `cloud`). Workflow replies store `run_id` and `trace_nodes`; clicking a node-trace pill focuses that canvas node and opens the Inspector. **Fork from here** clones the transcript up to the chosen message.

Workspace credential profiles live in `credential_profiles` and store environment variable names only (`env_var_name`, optional `secondary_env_var_name`). `GET/POST /api/credentials`, `PATCH/DELETE /api/credentials/{id}`, `POST /api/credentials/{id}/test`, and `GET /api/credentials/env-template` never return secret values. Responses include live `env_present` flags. The Explorer **Credentials** tab shows **SET** / **MISSING ENV**, **+ New Credential**, **Check configuration**, and **Copy .env Template**. `http`, `web_extract`, and `notify` nodes accept optional `credential_profile_id`; runtime injects the resolved header from `os.environ` and preflight warns when the referenced env var is unset.

## Phase 33 Model Arena and workflow tests

Phase 33 keeps schema-26. The toolbar **Arena** drawer runs `POST /api/arena/run` across 2–4 registered providers and stores each comparison in SQLite `arena_runs`. Candidates are badged `STANDARD` / `ABLITERATED` and `LOCAL` / `CLOUD`. Result cards show output, `latency_ms`, tokens, and cost (`$0.00` for local). **Pick Winner** calls `POST /api/arena/runs/{id}/vote`. **Apply to Canvas Node** copies `provider_id` and `model_id` into the selected `llm`, `agent`, `router`, or `crew` node with Undo support. `GET /api/arena/runs` lists history newest first; `DELETE /api/arena/runs/{id}` removes a comparison. Secrets stay in `api_key_env`.

Workflow regression cases live in `workflow_tests` and `workflow_test_runs`. `GET/POST /api/workflows/{workflow_id}/tests`, `PATCH/DELETE /api/workflows/{workflow_id}/tests/{test_id}`, `POST /api/workflows/{workflow_id}/tests/run`, and `GET /api/workflows/{workflow_id}/test-runs` (`?format=json` export) create, edit, run, and archive assertions: `status_ok`, `contains`, `not_contains`, `equals_path`, and `max_latency_ms`. The Explorer **Tests** tab and the Canvas **Tests** pill (`3/3 PASS` or `1 FAIL`) open the visual editor. Failed cases can be inspected in Canvas Replay.

## Phase 34 Agent Step Trace and workspace audit

Phase 34 keeps schema-26. Agent and crew runs persist secret-safe ReAct / tool-call steps in SQLite `run_agent_steps`. `GET /api/runs/{run_id}/agent-steps` returns ordered steps with `total_steps` and `total_duration_ms`; `?node_id=` filters one canvas node. Node outputs also include `agent_steps` in execution trace metadata. The Inspector and Visual Replay Scrubber render an expandable **Agent Step Trace** timeline with numbered `THOUGHT`, `TOOL`, `SKILL`, `MCP`, `HANDOFF`, and `FINAL` cards, actor badges, duration pills, status color, and JSON input/output previews.

Workspace mutations write `audit_events` without variable values, tokens, or env var contents. `GET /api/audit` filters by `workspace_id`, `entity_type`, `action`, and `q`, newest first, and supports `?format=json` and `?format=csv`. The Explorer **Audit** tab shows entity-type pills, search, chronological activity rows, and **Export JSON / CSV**.

## Phase 35 headless `reddington run`

Phase 35 keeps schema-26 and SQLite `user_version` unchanged. `reddington run --workflow <FILE|ID> [--input JSON | --input-file PATH] [--workspace ID] [--revision N] [--stop-after NODE] [--timeout SECONDS]` publishes (when a file changed) and executes one workflow with the same queue, worker loop, budgets, dead-letter queue, audit log, and agent step traces as the Studio, then prints the run view as JSON. It honours `REDDINGTON_DB` / `REDDINGTON_DATA_DIR`, so runs, notifications, cache entries, data-table rows, and pending human tasks produced from a terminal or CI appear in the Studio on the same database.

Exit codes are `0` succeeded, `1` failed / dead-letter / cancelled, `2` timed out (the run is cancelled), `3` waiting for human input (answer it in the Approvals Inbox), and `64` for invalid invocations. `--workspace` applies when a file is first published; `--revision` applies to stored ids. Workflow v2 documents still require operator authentication and are rejected. No flag accepts a credential: nodes resolve `api_key_env` names at execution time. `tests/studio_phase35_cli_smoke.py` runs `guardrail`, `web_extract`, `cache`, `data_table`, `notify`, and `media` headlessly. In the editor, **Copy CLI** (toolbar and `Cmd/Ctrl+K`) saves the workflow and copies its command.

## Phase 35 Clean N8N-style desktop shell

Phase 35 keeps schema-26 and every Phase 1–34 capability. The desktop Studio uses a slim left icon rail, a single-row header, and a spacious dotted canvas. Secondary actions live in the **•••** overflow menu. The permanent node palette is gone: **+** opens the **What happens next?** drawer with category rows and **Search Nodes**. Double-click a node to open the 3-pane editor (**INPUT** | **Parameters** | **OUTPUT**) with live `{{ ... }}` expression preview. **▶ Execute workflow** sits at the bottom-center of the canvas.

## Phase 36 token streaming and cancellation

Phase 36 keeps schema-26; the existing non-streaming endpoints behave as before. `integrations/openai_chat.py` accepts `"stream": true`, requests an OpenAI-compatible SSE completion (Ollama, llama.cpp, and cloud providers, `standard` or `abliterated`) and relays each delta; a provider that answers with plain JSON is delivered as one delta. `workflow_model::dispatch_stream` forwards deltas and kills the provider call as soon as its cancel future resolves. API keys still reach the helper only through the `api_key_env` variable and never appear in events.

All streams are `text/event-stream` responses with JSON `data`:

| Endpoint | Events |
|---|---|
| `POST /api/chat/sessions/{id}/messages/stream` | `start` `{stream_id, user}`, `run` `{run_id}` (workflow mode), `token` `{delta, node_id?}`, then `done` `{session, messages, assistant, cancelled}` or `error` `{message}` |
| `POST /api/arena/run/stream` | `start` `{stream_id, candidates}`, per candidate `candidate_start` `{candidate_index}`, `token` `{candidate_index, delta}`, `candidate_done` `{candidate_index, result}`, then `done` `{run, cancelled}` |
| `GET /api/runs/{id}/tokens/stream` | `snapshot` `{node_id, text}` for text produced before subscribing, `token` `{node_id, delta}`, `node_done` `{node_id}`, `end` `{run_id, state}` |

`POST /api/streams/{stream_id}/cancel` stops a chat or Arena stream; closing the connection (`AbortController`) does the same. A cancelled chat turn stores the text received so far as the assistant message (`cancelled: true`); a cancelled Arena run is saved with `cancelled` errors for unfinished candidates. `POST /api/runs/{id}/cancel` now also aborts the step in flight. Run tokens are relayed in-process, so with `REDDINGTON_WORKER=external` only the final node output arrives. `tests/studio_phase36_streaming_cancel_smoke.py` covers all three surfaces against a streaming mock provider.

In the Studio, `web/token-stream.js` consumes these endpoints without adding header controls: Cloudroom chat renders the reply as it arrives and **Send Thread** becomes **Stop** while streaming; Arena cards fill in per candidate and **Run Arena** becomes **Stop**; a running `llm` node shows a small live token preview inside its canvas node, and the existing **Cancel run** button stops the model call.

Phase 36 also bumps SQLite `user_version` to 52: `chat_sessions.system_prompt` stores an optional persona (create, `PATCH`, fork, and the thread **Persona** action), sent as a real system message on direct-model turns and rejected when it contains secret material. `POST /api/chat/sessions/{id}/messages` streams the same events when the request carries `Accept: text/event-stream` and answers JSON otherwise. Direct-model turns now resolve File Vault attachments: images reach multimodal models as data URIs and documents join the prompt as extracted text. Cancelling a run drops the step in flight, which kills the model, HTTP, or web-extract helper process it was waiting on (the bounded `code` sandbox runs to its own timeout). ACP providers stay unavailable in direct chat: ACP harnesses are operator-run and no subprocess is exposed to the web API by design.

## Phase 37 real subworkflows and MCP tool calls

SQLite `user_version` is 53 (`workflow_subworkflow_children`); workflows stay on schema-26.

**Subworkflow nodes start a real child run.** The parent step enqueues the child workflow on the shared queue with the mapped input, sleeps, and resumes when the child reaches a terminal state. Every child node therefore runs on the normal runtime: `llm`, `agent`, `compare`, `crew`, `router`, `http`, `mcp_tool`, and `human_input` (the child pauses in the Approvals Inbox and the parent resumes after the answer). The parent step output is its input plus the child's leaf outputs, `subworkflow_id`, and `subworkflow_run_id`; the run view's `subworkflow_traces[].child_run_id` links to the child run, which has its own steps, events, replay, and agent trace.

- A child that dead-letters or is cancelled fails the parent step (the node's `on_error` policy applies).
- Cancelling or dead-lettering a parent cancels the children it is waiting on, recursively.
- Cycles are refused across the whole ancestry chain, and depth is bounded by the node's `max_depth` (hard cap 8).
- Plan mode still expands the child as a dry-run preview without starting a run. A non-plan `permission_mode` on the binding is recorded in the trace; the child's own permission modes gate its nodes.
- Credentials are never copied into the child: its nodes resolve their own `api_key_env` at run time.

**`mcp_tool` nodes call the MCP server.** The step performs `initialize`, `notifications/initialized`, and `tools/call` against the connector, or `tools/list` when the node has no tool name.

| Binding field | Meaning |
| --- | --- |
| `connector_id`, `tool_name` | Connector and tool; an empty tool lists the server tools into `mcp_tools`. |
| `arguments` | JSON object; string values accept `{{input.field}}` and `{{vars.NAME}}`. |
| `arguments_path` | Payload path of an object merged under `arguments`. |
| `timeout_ms` | 100–120000, default 15000. |
| `fail_on_error` | Fail the step when the tool reports `isError` (default: record it). |

Step output adds `mcp_status: "called"`, `mcp_server`, `mcp_arguments`, `mcp_text` (joined text blocks), `mcp_content`, `mcp_structured` (`structuredContent`), `mcp_is_error`, and `mcp_duration_ms`. Timeouts and unreachable peers fail the step as `transient` (retried per the node's retry policy); protocol errors and strict tool errors fail as `invalid_output`.

- **HTTP connectors** use streamable HTTP (JSON or SSE replies, `Mcp-Session-Id`). The bearer token is read from the connector's `api_key_env` at call time and never stored, logged, or returned.
- **Stdio connectors** launch the connector command as a local process, so they only run when the server is started with `REDDINGTON_MCP_STDIO=1`; otherwise the step fails. The child process receives only `PATH`, `HOME`, and the connector's secret variable.
- **Builtin connectors** keep recording their health status without a remote call.
- `POST /api/mcp-connectors/{id}/tools` runs a live `tools/list`; the node editor's **Discover tools** button fills the tool-name suggestions from it, next to the new arguments, timeout, and fail-on-error fields.

## Phase 38 agent tool loop, agent memory, and skill versions

SQLite `user_version` is 54 (`agent_memories`, `studio_skill_versions`); workflows stay on schema-26.

**Tool loop.** An `agent` node whose binding (`allowed_tools`) or profile lists native tools runs an iterative loop: the model replies with `{"tool": "<id>", "arguments": {…}}`, the worker runs the tool, and the result goes back to the model until it answers in prose. The protocol is plain JSON in the reply, so it works with any chat model (standard or abliterated, local or cloud) without provider-specific function calling. The loop stops after `max_tool_iterations` calls (1–16, default 6) or the step's time budget, and cancelling the run aborts it. Every call is recorded in the Agent Step Trace with `invoked: true`, its arguments, result, duration, and status; tools that were only listed keep `invoked: false`. Agents without tools make a single model call exactly as before.

| Tool | Effect | Notes |
| --- | --- | --- |
| `fs_list`, `fs_read`, `fs_write` | read / write | Confined to `REDDINGTON_AGENT_WORKSPACE`; `..`, absolute paths, and symlinks that leave it are refused. Files up to 256 KiB; content that looks like a secret is not written. |
| `shell_run` | exec | Off unless the server runs with `REDDINGTON_AGENT_SHELL=1` **and** the node's permission mode is `full_access`. Runs `sh -c` in the workspace with a cleared environment, CPU/file-size limits, and a 1–60 s timeout. In the shared folder it is not an OS sandbox; in a sandbox of the run (Phase 53) it runs as that sandbox's own Linux user where the server can give one. |
| `web_fetch` | read | Uses the `web_extract` runtime and its SSRF policy. |
| `mcp_list`, `mcp_call` | read / write | Bridge to registered MCP connectors (same transport rules as `mcp_tool`). |
| `memory_read`, `memory_search`, `memory_write`, `memory_delete` | read / write | Per workspace and agent (the profile id, or the node id without a profile). |
| `skill_list`, `skill_read`, `skill_create`, `skill_update`, `skill_rollback` | read / write | Studio skills with version history. |

Plan mode never runs tools. Tool arguments and results pass through secret redaction before they reach the trace, and the model only ever sees tool ids it is allowed to use: a call to any other tool is treated as the final answer, not executed.

**Agent memory.** Memories are stored in `agent_memories` (256 per agent, values up to 4000 bytes, secret material refused). When an agent has a `memory_*` tool, its most recent memories (bounded to 12 entries / 2400 characters) are injected into the system prompt of later runs. `GET /api/agent-memory?workspace_id=&agent_id=&q=` lists them and `DELETE /api/agent-memory?workspace_id=&agent_id=&key=` removes one.

**Skill versions.** Every create or update of a Studio skill — by an operator through the API or by an agent through `skill_create` / `skill_update` — records a snapshot in `studio_skill_versions` with its author and optional note. `GET /api/studio-skills/{id}/versions` lists them, and `POST /api/studio-skills/{id}/rollback {"version": n}` restores one (the restore is itself a new version). The Explorer **Skills** tab shows a **Versions** button per skill with **Restore** actions.

**Studio.** The agent node editor has **Agent tools** and **Max tool calls per step** fields with a hint listing the catalog from `GET /api/agent-tools` and which tools are switched off on this server.

## Phase 39 integrations hub

SQLite `user_version` is 55 (`mcp_connector_tools`, `integration_packages`, `integration_plugins`, `oauth_connections`); workflows stay on schema-26. The hub adds no node kinds: everything it produces is an ordinary `mcp_tool`, `http`, or `code` node, so it works on the canvas, in `reddington run`, and through agents. Open it in **Explorer > Integrations**; its actions also appear in the node drawer under **Integrations**.

**1. MCP server catalog.** `GET /api/integrations/mcp-catalog` lists presets (Gmail, Google Drive, Sheets, Calendar, Notion, Slack, GitHub, Linear, Jira, Trello, Stripe, HubSpot, Postgres, MySQL, Supabase, AWS S3, Airtable, Filesystem). `POST /api/integrations/mcp-catalog/{id}/install` creates the MCP connector in one step (body may override `id`, `name`, `endpoint`, `command`, `api_key_env`) and runs `tools/list`; discovered tools are stored and returned by `GET /api/integrations/actions` as ready `mcp_tool` nodes. `POST /api/integrations/mcp-connectors/{id}/discover` refreshes them. Agents reach the same servers through the `mcp_list` / `mcp_call` tools. **Presets are editable templates that were not verified against each vendor**: presets without a reference server need your own endpoint or command, and stdio servers need `REDDINGTON_MCP_STDIO=1`.

**2. API import.** `POST /api/integrations/import-spec` takes `spec` (OpenAPI 3 or Swagger 2 as JSON or YAML, or a Postman v2 collection) or `url` (downloaded with the HTTP node's SSRF policy, up to 1 MiB). Each operation becomes an `http` node with method, URL, `{{input.*}}` placeholders for path parameters, required query/header parameters, and JSON body fields; the detected security scheme is reported so you can attach a credential profile. Packages: `GET /api/integrations/packages`, `GET|DELETE /api/integrations/packages/{id}`. The YAML reader covers the block style specs are written in; anchors, tags, and nested flow collections are refused. Up to 400 operations per spec; `HEAD`/`OPTIONS`/`TRACE` are skipped and listed.

**3. Credential templates and OAuth2.** `GET /api/integrations/credential-templates` lists header/prefix/base-URL templates for 36 apps (Google Workspace, WhatsApp via Evolution API, Telegram, Slack, Discord, Chatwoot, Twilio, SendGrid, Notion, GitHub, Jira, ClickUp, Trello, Linear, Todoist, Airtable, Postgres, MySQL, MongoDB, Redis, Supabase, AWS S3, Stripe, HubSpot, Pipedrive, WooCommerce, ElevenLabs, Apify, OpenAI, Anthropic, Gemini, OpenRouter, Ollama); `POST …/{id}/apply` creates a credential profile from one. Databases, S3, and Ollama are marked as connection settings rather than HTTP profiles. Templates are starting points, not verified against each vendor.

OAuth2 connections (`GET|POST /api/integrations/oauth`, `GET|DELETE …/{id}`) store only URLs, scopes, and the **names** of the environment variables holding the client id, client secret, and an optional long-lived refresh token. Supported grants: `authorization_code` (with PKCE S256: `POST …/{id}/authorize` returns the URL to open; the provider redirects to `/api/integrations/oauth/callback`), `client_credentials`, and `refresh_token`. Access and refresh tokens are kept **in server memory only** and renewed automatically shortly before expiry; they never reach SQLite, API responses, logs, or run output. Consequence: after a restart an authorization-code connection must be authorized again unless `refresh_token_env` is set. A connection id is used anywhere a credential profile id is (`http`, `web_extract`, `notify`), and an MCP connector can use one as its bearer by setting `api_key_env` to the connection's `token_env_var`. Profile ids and connection ids share one namespace.

**4. Plugins and n8n.** A plugin is a JSON manifest (`manifest_version: 1`, `id`, `name`, `version`, optional `credential.env_var_name`, and `operations` of type `http`, `mcp`, or `script`) installed at runtime with `POST /api/integrations/plugins` — no rebuild. `POST …/plugins/validate` checks one, `PATCH …/plugins/{id} {"enabled": false}` hides its operations, `DELETE` removes it. Each operation is validated with the same rules as the node it becomes; manifests containing secret material are refused. WASM adapters are not implemented and are rejected. `POST /api/integrations/n8n/convert` converts an exported n8n workflow on a best-effort basis: triggers, HTTP Request, Set/Edit Fields, and Wait are mapped; other nodes become labelled placeholders; credentials and JavaScript are not converted (Phase 61 below lists everything the converter reads today). The reply carries the workflow, an importable bundle, and a report (`mapped`, `pending`, `dropped`); `"save": true` imports it in plan mode.

## Phase 40 channel gateways and worker pool

SQLite `user_version` is 56 (`channel_gateways`, `channel_messages`, `channel_routine_deliveries`, plus the unversioned `queue_workers` and `queue_metrics`); workflows stay on schema-26 and no node kind was added.

**Channel gateways.** A gateway connects one chat channel to one workflow: an inbound message starts a run and the run's reply goes back to the same chat. Manage them in **Explorer > Integrations > Channel gateways** or through the API: `GET|POST /api/channels`, `GET|PATCH|DELETE /api/channels/{id}` (`PATCH {"enabled": false}` pauses one), `GET /api/channels/{id}/messages` (the in/out log, last 500 per gateway), and `POST /api/channels/{id}/send {"chat_id", "text"}` for an operator-initiated message. A gateway stores `channel` (`telegram`, `slack`, `discord`, `whatsapp`), the target (`workflow_id`, or `agent_profile_id`, which publishes a `channel-<id>` trigger-to-agent workflow for that profile), `token_env` and `secret_env` (**names** of environment variables; values are refused), optional `base_url` / `instance`, `reply_mode` (`auto` or `none`) and `reply_field` (default `reply`).

The run input is `{channel, gateway_id, chat_id, user, text, thread_id, message_id}`. When the run succeeds, the first leaf node output carrying `reply_field` is sent back; a run without it is logged as `no_reply`, and a failed run or failed send as `failed` with a short reason. Messages that look like secret material are logged as withheld and start no run. A webhook retry of the same message returns the first run instead of starting another.

The channel calls `POST /api/channels/{id}/inbound`. That route has no operator session; each request is authenticated per channel, and unknown, disabled, and unverified requests all get the same 401:

| Channel | Inbound verification | Reply call |
| --- | --- | --- |
| Telegram | `X-Telegram-Bot-Api-Secret-Token` equals `secret_env` (the `secret_token` given to `setWebhook`) | `{base}/bot<token>/sendMessage` |
| Slack | `X-Slack-Signature` (HMAC-SHA256 of `v0:timestamp:body` with the signing secret, 5 minute window); answers the `url_verification` challenge | `{base}/chat.postMessage` with `Authorization: Bearer`, threaded on the original message |
| WhatsApp | `X-Reddington-Channel-Secret` or `Authorization: Bearer` equals `secret_env`; Evolution API `messages.upsert` events | `{base_url}/message/sendText/{instance}` with the `apikey` header |
| Discord | `X-Reddington-Channel-Secret` equals `secret_env`; body `{id, channel_id, author, content}` | `{base}/channels/{id}/messages` with `Authorization: Bot` |

Limits to know about: **Discord has no native inbound here.** Discord delivers messages over its Gateway WebSocket and signs interaction webhooks with Ed25519; neither is implemented, so a small relay (a bot that forwards messages to the inbound URL with the shared secret) is required, while outbound uses the Discord REST API directly. Text messages only: media, buttons, and edits are ignored. **None of the four vendor APIs was called during development**: the request shapes follow their public documentation and were exercised against local stand-ins, so verify with a real account before relying on them. Private API hosts (a self-hosted Evolution API on the same machine) need `REDDINGTON_ALLOW_LOCAL_CHANNELS=1`. Telegram's API takes the bot token in the request URL; that URL is built in memory for each send and is never stored or logged.

**Routine deliveries.** `POST /api/channels/{id}/routine-deliveries {"chat_id", "profile", "routine_key"?}` forwards that agent profile's routine inbox to the chat (`GET` lists rules, `DELETE …/{rule}` removes one). Only items published after the rule is created are forwarded, each exactly once, in order; a failed send is retried after 30 seconds. The local inbox is unchanged.

**Worker pool.** `REDDINGTON_WORKERS=N` (1 to 16, default 1) runs N queue workers in the server process; `reddington worker` processes can be added alongside. Claims are atomic (one immediate SQLite transaction per claim), so a step is never run by two workers. Every worker records a heartbeat every 3 seconds; when a registered worker has been silent for 15 seconds its leases are reclaimed even if their deadline is far away (previously a crashed worker held a long model or HTTP lease until the deadline). On Ctrl+C or SIGTERM (`docker stop`) workers sign off and release their leases at once. `/api/system/health` now carries `queue`: `workers_configured`, `workers_alive`, `workers_busy`, `ready_steps`, `leased_steps`, `sleeping_steps`, `open_runs`, `claims`, `lease_recoveries`, `peak_concurrency`, and the per-worker list; the System Health dialog shows the summary. SQLite still serialises writes, so extra workers help with steps that wait (model calls, HTTP, MCP, scripts), not with pure nodes.

## Phase 41 optional sign-in roles and audit actor

SQLite `user_version` is 57 (`audit_events` gains `actor` and `actor_role`); workflows stay on schema-26.

**Sign-in stays optional.** Without `REDDINGTON_AUTH_FILE` nothing changes: the local user is the owner and no session is needed. With it, every API request needs a session (`POST /api/session`, 30 minute tokens, one live session per member) and each member has one role:

| Role | May do |
| --- | --- |
| `owner` (also accepted: `operator`) | Everything: providers, credential profiles, MCP connectors, integrations, OAuth2 connections, channel gateways, workspaces and budgets, publishing workflows as APIs, approving effects, the audit log and the member list. |
| `editor` | Build, run, test and delete workflows; chat, arena and agents; triggers and routines; variables, tables, files, knowledge, prompts, evals and skills. Reads the configuration but cannot change it. |
| `viewer` | Read-only: `GET` on what an editor can see. No model calls. |

The existing `profile` role (one agent profile's goals, routines and memory) is unchanged and is not a Studio role.

**One policy, closed by default.** `src/access_roles.rs` holds a single table of route prefixes with the role needed to read and to write; the `authorize` middleware applies it to every protected route. A route that is not in the table needs the owner, so a new endpoint is closed to editors and viewers until it is listed. A refused request answers `403` with `Your role is <role>; this action needs the <role> role`. Limits to know about: an editor is a trusted role — a workflow can call models, HTTP endpoints and (when the server enables them) code and agent tools, and an editor can run any workflow. Viewers can read configuration screens, which show the **names** of environment variables and whether they are set, never their values.

**Members.** Create an entry with `reddington auth-entry <id> <owner|editor|viewer>`: it prints a fresh sign-in token (shown once, hand it to that person) and the entry to append to the JSON list in the auth file, which stores only the token's SHA-256. The file must be private (`chmod 600`), holds up to 32 principals and needs at least one owner; the server reads it at start; after editing, restart or reload the members (see Phase 47). `GET /api/access` tells any member who they are and what they may do (`role`, `can.read|edit|admin`); `GET /api/access/members` lists members and whether each is signed in (owner only, no verifier or token).

**Audit actor.** Every audit event now records who made the change: the member id and role, `local-operator` / `owner` when sign-in is off, or `system` for changes made by workers, schedules and inbound webhooks. Events written before this version are attributed to `local-operator`. `GET /api/audit` accepts `actor=<id>`, free-text search covers the actor, and the CSV export ends with `actor,actor_role`. In the Studio the sign-out button shows the member and role, a viewer's Save and Execute controls are inactive, and **Explorer > Audit** shows the actor on each event and, for the owner, the member list.

## Phase 42 shareable packages

SQLite `user_version` is 58 (new table `studio_packages`); workflows stay on schema-26.

A package is one `.reddington.json` file that carries chosen workflows together with what they use, and lists what it needs from the instance that imports it.

| Part | What it holds |
| --- | --- |
| `contents.workflows` | The chosen workflows, plus the sub-workflows and error workflows they call |
| `contents.prompt_templates`, `contents.skills` | Chosen prompts and skills, plus skills the workflows name |
| `contents.data_tables` | Table schemas (name, description, columns). Rows are never packed |
| `contents.variables` | Workspace variables the workflows read as `{{vars.NAME}}` |
| `requirements.providers` | Each model provider the workflows use: id, `model_tier` (`standard`/`abliterated`), `location` (`local`/`cloud`), model id and the name of its key variable |
| `requirements.credentials`, `requirements.mcp_connectors` | Credential profiles and MCP connectors by id, kind and environment variable name |
| `env_template` | A `.env` template with every variable name and no values |
| `integrity.sha256` | Hash of the rest of the file, checked on inspect and import |

A package is not a workspace bundle. The bundle (Explorer > Workspaces) copies a whole workspace as it is; a package carries a chosen part and is remapped to the providers and credentials of the instance that imports it. Each import refuses the other's file.

**No secret values.** A package holds environment variable names only. Export, inspect and import all refuse a file that contains secret-looking material.

**Integrity, not authorship.** The hash shows a file was not changed after export. It does not prove who made it: anyone can produce a valid package. Only import packages from people you trust, and inspect first.

| Endpoint | Use |
| --- | --- |
| `POST /api/packages/export` | `{id, name, version?, description?, author?, workflow_ids, prompt_ids, skill_ids, table_names, include_dependencies?}` returns the package |
| `POST /api/packages/inspect` | `{package}` returns contents, each need with `status` (`available`, `needs_mapping`, `missing`), `suggested` and `candidates`, which environment variables are set, and what already exists here |
| `POST /api/packages/import` | `{package, provider_map, credential_map, connector_map, mode, dry_run}` rewrites the workflows to the mapped local ids and imports them |
| `GET /api/packages`, `GET`/`DELETE /api/packages/{id}` | Installed packages. Forgetting one keeps what it imported |

Import rules:

- Provider suggestions keep the model tier and the location. An `abliterated` local need is never matched to a `standard` or cloud provider automatically; you may still choose any enabled provider yourself.
- A model provider that is neither present nor mapped stops the import with a message naming it, because a workflow cannot be saved with an unknown provider. An unmapped credential profile or MCP connector is a warning: the workflow imports and that node fails until the id exists.
- `mode` is `skip_existing` (default) or `overwrite`. Existing data tables always keep their columns and rows.
- `dry_run: true` reports what would be created and changes nothing.

In the Studio: Explorer > Integrations > Packages. Export by ticking workflows, prompts, skills and tables in the checklists; import by pasting or choosing a file, pressing **Inspect package**, picking a local provider and credential for each need, then **Preview import** or **Import**. With sign-in on, viewers can list packages and editors can export and import.

## Phase 44 token streaming for every model node

No schema change: SQLite `user_version` stays 58 and workflows stay on schema-26.

Until now only `llm` nodes showed their text while the model was still writing. Now every node that calls a model does:

| Node | What streams into its canvas preview |
| --- | --- |
| `llm` | The reply (unchanged) |
| `agent` | Each model turn of the tool loop |
| `crew` | Each member's turn, in order |
| `router` | Each provider attempt, including fallbacks |
| `compare` | Each candidate, one after the other |
| `loop` with an `llm` or `router` action | Each item's call |

When a node makes several calls, each one starts on its own line with `▸ provider · model`, so the preview shows who is answering. The events are the same as before: `GET /api/runs/{id}/tokens/stream` sends `snapshot`, `token` (`node_id`, `delta`), `node_done` and `end`. Workflow-mode chat relays them too.

**Cancelling.** `POST /api/runs/{id}/cancel` (or **Cancel run**) stops the provider call in flight for all of these nodes, not only `llm`.

**Changed behavior.** These nodes now ask the provider for a streamed reply (`stream: true`) on every call. A provider that ignores the flag still works: its whole reply arrives as one piece.

Still not streamed: the eval suites, the workflow generator, and the one-shot repair call that fixes a reply against a JSON schema.

## Phase 45 attach local files to a headless run

No schema change: SQLite `user_version` stays 58 and workflows stay on schema-26.

`reddington run --workflow <FILE|ID> --attach <FILE>` stores a local file in the File Vault and hands it to the run, so a `media` node no longer needs a file uploaded through the Studio first.

- Repeat `--attach` (or `-a`) for up to 8 files, 10 MiB each, the same limit as a Studio upload.
- Each file goes to the vault of the workspace the workflow lives in and is added to `input.attachments` as `{file_id, filename}`. Entries already in `input.attachments` are kept.
- A `media` node without a fixed `file_id` reads the attachments; a node with a `file_id` keeps using that file.
- A missing or oversized file, or an `input.attachments` that is not a list, stops the command with exit code 64 before any run starts.
- Every invocation stores the file again: the vault keeps one entry per attach, as it does for repeated Studio uploads.

## Phase 47 manage members without a restart

No schema change: SQLite `user_version` stays 58 and workflows stay on schema-26. This applies only when sign-in is on (`REDDINGTON_AUTH_FILE`).

Until now a member or role change meant editing the sign-in file by hand and restarting the server. Now an owner does it while the server runs:

| Action | How |
| --- | --- |
| Add a member | On the server's machine: `reddington auth-entry <id> <owner\|editor\|viewer> --write`. It appends the member to the sign-in file (creating it, private to its owner, for the first owner) and prints the one-time token. Then press **Reload members** |
| Reload the file | Studio: Audit tab > Manage members > **Reload members**, or `POST /api/access/members/reload` |
| Change a role | The role menu beside the member, or `PATCH /api/access/members/{id}` with `{"role": "editor"}` |
| Remove a member | **Remove**, then **Confirm remove**, or `DELETE /api/access/members/{id}` |

Rules:

- **Tokens never travel over HTTP.** The API changes roles and removes members; it never creates or returns a token. A new token exists only in the terminal where `auth-entry` ran, and the file stores its SHA-256.
- Only an owner can use these routes. Nobody can change or remove their own membership, so at least one owner always remains.
- A member whose role or token changed, or who was removed, is signed out at once and must sign in again. Other sessions continue.
- Role changes and removals rewrite the sign-in file in one step, keeping it private (`0600`). The server needs write access to that file's folder; if it has none, the change is refused and nothing changes.
- A file that is not valid, is readable by other users, has no owner, or would drop the owner who is reloading it is refused, and the running members stay as they were.
- Profile principals and memory-sharing settings still change only at restart.
- Every change is recorded in the audit log with the owner who made it.

## Phase 49 token streaming from a separate worker process

SQLite `user_version` became 59 with this phase (one new table, `run_token_chunks`); workflows stay on schema-26. Phase 50 below hardened this relay: read it for fencing, limits and retention.

With `REDDINGTON_WORKER=external` the server executes nothing itself and one or more `reddington worker` processes do the work, sharing only the SQLite file. Until now the canvas and chat showed such a run's model text only when the step finished. Now the text streams as it does with local workers, through the same `GET /api/runs/{id}/tokens/stream` and chat streams; no client changes.

How it travels:

1. The worker gathers the text of each model call for about 120 ms and appends it to `run_token_chunks` as one row, so a fast model costs a few small writes a second, not one per token.
2. The server reads new rows about five times a second while runs are active (once a second when idle) and republishes them to its subscribers.
3. When a run ends, its stream waits for that run's relayed text before sending `end`: until the worker's end marker for each attempt has been read, at most 2 s.

Things to know:

- Expect text to appear roughly 0.2–0.4 s later than with local workers.
- Rows are a short-lived relay, not a record. A janitor deletes them on a timer (two minutes after they are written, by default), and the step's final output is stored as before. They hold model output only; Reddington never writes a credential there, but it cannot know what a model chose to say.
- A server that runs its own workers writes nothing to this table, and its streams end without the extra wait.
- Cancelling a run already reached a worker process (it watches the run's state in the store) and still stops the model call in flight.
- If a worker process dies in the middle of a model call, the partial text stays on screen until the step is retried (the stream then says a new attempt began and the old text is cleared) or the run ends.

## Phase 50 operational protection

SQLite `user_version` becomes 60 (the relay table gains the attempt's fencing token); workflows stay on schema-26. The audit behind this phase, its tests, its measurements and what is still open are in `docs/OPERATIONAL_PROTECTION.md`.

What an operator notices:

- **Member changes.** A removed, demoted or re-tokened member is signed out at once, and any run, chat or Arena stream they had open ends within half a second. A change is refused, and nothing is touched, if its audit entry cannot be written. Refused attempts appear in the audit log with who tried and why. `reddington auth-entry --write` and the Studio can be used at the same time without losing entries; both take a lock file next to the sign-in file (`<file>.lock`).
- **Retried nodes.** When a step is retried, the token stream sends `node_begin` with the new attempt and the canvas clears the old attempt's text.
- **Incomplete preview.** If live text is dropped under load, the stream sends `gap` and the canvas preview says so in its tooltip. The node's stored output is complete.
- **Workers that stop or die.** A worker asked to stop hands over its last text first. If a worker dies, its step is taken over after the usual 15 s, and nothing the dead or frozen worker sends afterwards is accepted.
- **Retention.** Relayed text is deleted two minutes after it is written (one hour for a run that never finished), and expired cache entries are deleted, on a timer that does not depend on activity. Backups carry no relayed text.
- **Limits.** `REDDINGTON_STREAM_*` and `REDDINGTON_JANITOR_SECS` (listed in `.env.example`) tune the bounds. A value outside its range stops the server or worker from starting.
- **Health.** `GET /api/system/health` has a `protection` section with the limits in force and counters of what was refused, dropped or purged.

Token stream events are now `snapshot`, `node_begin`, `token`, `gap`, `node_done` and `end`. Clients that ignore unknown events keep working.

Not done here, and why, is listed in section 7 of `docs/OPERATIONAL_PROTECTION.md`: encryption at rest, retention of runs and chat history, per-user quotas.

## Phase 51 history retention

No schema change (`user_version` stays 60). Details and tests: section 8 of `docs/OPERATIONAL_PROTECTION.md`.

By default the Studio keeps all history. An operator can set keep times, in days:

- `REDDINGTON_RETAIN_CHAT_DAYS`: chat threads that are not pinned, after their last activity.
- `REDDINGTON_RETAIN_TRACE_DAYS`: agent step traces, trigger history, notifications, channel messages, closed dead-letter entries, and Arena, eval and workflow test runs.
- `REDDINGTON_RETAIN_AUDIT_DAYS`: audit events.

What to know:

- To keep a chat thread whatever its age, pin it. Open dead-letter entries are never removed. Runs and their step outputs have a keep time of their own since Phase 100 (next section).
- Removal happens on the janitor's timer (`REDDINGTON_JANITOR_SECS`, 30 s by default), also on an idle server, at most 2,000 rows per table per pass.
- Each pass that removes something adds one "History retention" entry per workspace to the audit log, with counts only.
- System Health shows the keep times in force under "History retention"; `GET /api/system/health` has them in `protection.retention` (`null` means kept for ever).
- A value that is not a whole number from 1 to 3650 stops the server from starting.

## Phase 100: a keep time for run data

No schema change (`user_version` stays 65). Details, measurements and tests: "Run data" in section 8 of `docs/OPERATIONAL_PROTECTION.md`.

Until now a run kept its input and every step's output for ever. `REDDINGTON_RETAIN_RUN_DAYS` (1 to 3650, off by default) sets how many days they are kept after the run ended.

- **The run stays, its data goes.** A run past its keep time is still in the executions list with its state, times, steps, token counts and cost. Its input, the outputs and failures of its steps, and the copies other tables kept of them are removed.
- **In the Studio** the run's pill reads `#12 · succeeded · data removed`, the result pane says why it is empty, and **Replay** is not offered. `GET /api/runs/{id}` returns `expired_ms`.
- **What is refused**: a replay of the run, a request that reuses its idempotency key, and continuing from a checkpoint of the run, all with 409 and the reason. A replay from the dead-letter queue still works, because the entry keeps its own copy of the input.
- **What is never touched**: runs that have not ended, including runs paused on a form or an approval, however old.
- **What it does not cover**: dead-letter entries, trigger history, notifications and chat messages that mention the run. Set `REDDINGTON_RETAIN_TRACE_DAYS` and `REDDINGTON_RETAIN_CHAT_DAYS` for those.
- Budgets and analytics do not change.
- System Health shows the keep time as `run data N d` on the "History retention" line.

Compared with n8n: n8n prunes whole executions by age and by count, on by default. Here the keep time is off by default, goes by age only, and keeps the run's row.

## Phase 101: Import cURL in the HTTP node

No schema change. The reader is `src/curl_import.rs`; the page part is `web/curl-import.js`.

Open an HTTP node, expand **Import cURL** at the top of its parameters, paste a command and press **Import into this node**. Method, URL, headers, query parameters, body and timeout are filled from the command; the pasted text is cleared from the page; save the workflow to keep the result.

- **Credentials are not imported.** A workflow stores the name of an env var or a Credential Profile, never a key. `Authorization`, `Cookie`/`-b`, `-u`, `--oauth2-bearer`, a user and password in the address, and headers or query fields whose name or value looks like a key are left out. The block lists them by name and says what to set instead: "Auth env var" or a bearer profile for a bearer token, a basic-auth profile for `-u`, an API-key-header profile for a key header. The node's own "Auth env var" and Credential Profile are not changed by an import.
- **What is read**: `-X`, `-H`, `-d`/`--data*`, `--data-urlencode`, `--json`, `-G`, `--url`, `--url-query`, `-A`, `-e`, `-r`, `-m`; quotes, `$'…'`, backslashes and line continuations as bash writes them; joined short options (`-sSL`). A body that is JSON is stored as JSON; form data is joined with `&` and marked `application/x-www-form-urlencoded`, as curl does.
- **What is said and not done**: `-k` (the node always checks certificates), a private address (tick "Allow private hosts"), a long key-like part of the address (it is stored as written), `{{ }}` in the request (a node reads it as an expression), a time limit outside 100–30000 ms.
- **What is refused or left out**: an option the reader does not know (by name), HEAD and OPTIONS, more than one address or `--next`, multipart forms (`-F`), files (`@file`, `-T`), a command in Windows `cmd` quoting, a body that holds what looks like a key.
- **API**: `POST /api/integrations/curl/import` with `{"command": "…"}` answers `{"http", "left_out", "credential", "ignored", "notes"}`. It stores nothing and writes no audit entry; with sign-in on it needs the editor role.

Compared with n8n: n8n's import keeps the `Authorization` header as a plain header parameter of the node. Here it is left out and named.

## Phase 102: the published completions route streams as the model writes

No schema change. The rule is `src/answer_stream.rs`; the route is `completion_stream` in `src/published_apps_api.rs`.

A client of `POST /v1/chat/completions` that sends `stream: true` reads the answer of a published workflow while the model writes it:

- **Which workflows.** The workflow must end in one `llm` node: the only node nothing follows, writing `reply`, with no output schema. A workflow with a `condition`, a `switch` or a node whose errors continue or take an error branch is left out, because which node answers is only known when the run ends. Those workflows, and any that end in another node, send the whole answer in one frame at the end, as before.
- **What is sent.** Whole words only, after the same redaction the stored answer gets. A word that is still being written is held back, so a key the model writes cannot leave in pieces.
- **The stored answer decides.** When the run ends, what is still missing is sent and the stream ends with `finish_reason: "stop"` and `usage`. If what was sent is not how the stored answer begins (the node ran a second time and said something else), the stream ends with the error frame `answer_changed` and no `stop`: sent words cannot be taken back. A second attempt that says the same from the start goes on normally.
- **Waiting.** The stream gives up after 20 seconds without text (`run_unfinished`), not 20 seconds after the request. A caller who hangs up does not stop the run, and the call is still counted.
- **Separate worker.** With `REDDINGTON_WORKER=external` the text crosses to the server through the database and arrives while it is written, later than with workers inside the server (in the smoke the first words came about 0.8 s later).

The object returned without `stream` is unchanged. Compared with n8n: n8n streams an AI Agent's answer from a Webhook or Chat Trigger whose response mode is streaming; here the stream is in the OpenAI chat-completions format, from any published workflow of the shape above.

## Phase 165: a workflow fetched from an address

`fetch_document` in `src/integrations_hub.rs` (the download the spec import already used), `bundle_from_fetched` in `src/workflow_resilience.rs`, the route in `src/workflow_resilience_api.rs`.

```bash
curl -X POST "$BASE/api/workflows/fetch-url" -H 'Content-Type: application/json' \
  -d '{"url": "https://raw.githubusercontent.com/acme/flows/main/triage.json"}' > fetched.json
# read fetched.json, then:
curl -X POST "$BASE/api/workflows/import" -H 'Content-Type: application/json' -d @fetched.json
```

The answer is `{"bundle": {"format": "reddington.workflow", "workflow": {...}}}`, which is the body the import takes. Fetching and importing are two calls on purpose: a document from somewhere else is read before it becomes a workflow that can run.

| The address answers with | Result |
| --- | --- |
| an export bundle, `{"workflow": ...}` or a bare workflow document | the bundle |
| the same served as text (a raw file host) | the bundle |
| an n8n export | refused: convert it under Integrations |
| a page, other JSON, raw secret material, an invalid workflow | refused, without repeating what was fetched |
| more than 256 KiB, an error status, a private or loopback host | refused |

A link to a file's page on a code host answers with a page, not with the file: use the raw address.

## Phase 180: a workflow's own count of runs that keep their data

Phase 108 let a workflow say for how many minutes its runs keep what they carried. Some workflows are better served by a number: "the last twenty that succeeded, and the last hundred that failed", whatever their age.

| Field of the workflow | In the editor (`•••` menu) | Applies to |
| --- | --- | --- |
| `run_keep.success_count` | Successful runs that keep data | runs that ended `succeeded` |
| `run_keep.failure_count` | Failed runs that keep data | runs that ended any other way: failed (dead-letter), cancelled, stopped at a ceiling |

Each is optional, from 1 to 100,000, and stands beside `success_minutes` and `failure_minutes`.

```json
{ "run_keep": { "success_count": 20, "failure_count": 100, "success_minutes": 1440 } }
```

- **Which runs keep their content.** Of the workflow's runs that ended that way, the ones that ended last, as many as the count. A run loses its content once that many have ended after it.
- **What counts.** Every run of the workflow that ended the same way: a replay, a run started by hand, a sub-workflow's run of it, a run of another revision, a run that has already lost its content. A failure never pushes out a success, and another workflow's runs push out nothing.
- **Judged by its revision.** A run is held to the count of the revision it ran with. A run of a revision without a count is never taken by a count; taking the count away does not spare the runs that ran with it.
- **Whichever comes first.** With minutes and a count on the same runs, the content goes at the first that is reached; `REDDINGTON_RETAIN_RUN_DAYS` and `REDDINGTON_RETAIN_RUN_COUNT` hold beside them. A workflow cannot ask for more than the instance gives.
- **When.** At the janitor's next pass after the run goes over the count, also while the server is idle. Not at the moment the newer run ends.
- **What a run loses, what is left alone, and the audit entry** are those of Phase 108 and Phase 100, by the same code: the run stays listed and refuses a replay with the reason; the dead-letter queue keeps its own copy of the input; each pass that removes anything writes one audit entry per workspace, with `runs_by_workflow_setting`.
- **Ties.** Runs that ended in the same millisecond as the oldest kept one are kept with it, as the instance's count does.
- **Nothing stored.** The counts are read from the revisions; SQLite `user_version` stays 72.

Compared with n8n: n8n prunes by a count of executions for the whole instance and chooses per workflow whether an outcome is saved at all. Here the count is per workflow and per outcome, the run is always listed, and one run is the least that can be asked for.

## Phase 179: a schedule that repeats may be spread with `jitter:`

`split_jitter`, `jitter_offset_ms` and `next_due_ms` in `src/workflow_nodes.rs`; `next_trigger_due_ms` and the four places a trigger's next run is set in `src/studio_triggers.rs`; `next_due` in `src/workspace_routines.rs`. No workflow schema change and no SQLite change.

Twenty workflows scheduled `0 9 * * *` all start in the same second and ask the same model provider at once. A schedule line that repeats may end with how far its times may be moved:

| Line | Runs |
| --- | --- |
| `0 9 * * * jitter:5m` | every day, between 09:00:00 and 09:05:00 UTC |
| `TZ=America/Sao_Paulo 0 9 * * MON-FRI jitter:10m` | on weekdays, in the ten minutes from 09:00 in São Paulo |
| `@every 15m jitter:30s` | each wait is 15 minutes and up to 30 seconds more |
| `interval:60 jitter:10s` | each wait is 60 to 70 seconds |

`jitter:` is written last, with one unit (`s`, `m`, `h`), a whole number, from 1 second to 1 hour. It goes on the schedule of a trigger node and on the schedule of a routine. A workflow's own `time_zone` is still written before a cron line, and the jitter stays last.

**How much later** is whole seconds from none up to the length, and it is worked out, not drawn at the moment: from the trigger's place (workspace, workflow, node) or the routine's id, and from the time being moved. So:

| What happens | The moment |
| --- | --- |
| two triggers written alike | differ |
| the same trigger, another day | differs |
| the workflow is saved again, or the trigger is changed without a new line | stands, also after the line's own time has passed |
| the server is restarted | stands |

Nothing is stored for it: the next run time kept with the trigger or routine is the moved one, and it can be worked out again from the line.

A cron line keeps every one of its times. The next run is the earliest of its moved times still ahead, so a save between 09:00 and the moved 09:03:20 does not lose that day. For the same reason a line first set at 09:02 runs today if today's moved time has not come yet. An interval has no times of its own: its wait is counted from the last run, or from the save, and then lengthened.

The trigger's line reads `cron 0 9 * * *, each time up to 5m later · next 2027-01-05T09:03:20Z`, and the canvas badge ends with `+≤5m`.

Refused when the workflow or routine is saved, with what `jitter:` takes: a jitter that is not last (`jitter:5m 0 9 * * *`), a length that is not one (`jitter:5`, `jitter:soon`), more than 1 hour (`jitter:2h`), and a jitter on a line that fires once (`at:… jitter:5m`, `in:30m jitter:5m`).

The limits are in `docs/RELEASE_READINESS.md`: the amount can be worked out by anyone who can read the workflow, a jitter longer than the gap between two times runs them out of order, and an interval with a jitter drifts.

## Phase 178: `reddington doctor` says whether an installation is in order

`src/studio_doctor.rs` (the checks), `src/doctor_cli.rs` (the command), four more checks and the levels in `self_check` of `src/studio_system.rs`, `renderChecks` in `web/system-health.js`. No workflow schema change and no SQLite change.

```sh
reddington doctor
```

```
ok       listen_address       127.0.0.1:3217; nothing answers there now (no server is running)
ok       members              no sign-in is set up: whoever reaches the address is the operator, and it is reached from this machine only
ok       worker_settings      the server carries out runs itself, 1 at a time
ok       sandbox_settings     sandbox settings read
ok       harness_settings     harness settings read
ok       session_isolation    this process can keep a session apart at level `namespaces`, which is what the settings ask for or more
ok       limit_settings       limits read
ok       database_file        .reddington/workflows.sqlite, layout 72
ok       database_read        read 12 workflows
ok       database_write       sqlite write round-trip succeeded
ok       database_integrity   sqlite found the database file whole
ok       starter_templates    ...
ok       node_registry        ...
ok       helper_scripts       ...
WARNING  model_providers      1 of 2 enabled providers name a key variable that is not set here: openrouter (OPENROUTER_API_KEY)
                              fix: set the variable in the environment the server starts with, and start it again
ok       credential_profiles  3 credential profiles, every variable they name is set
WARNING  dead_letters         2 failed runs wait in the dead-letter queue
                              fix: open Explorer > DLQ: replay them or dismiss them
17 checks: 15 ok, 2 warnings, 0 failed, 0 skipped
```

`--json` prints `{ok, failed, warnings, skipped, checks: [{name, ok, level, detail, fix, duration_ms}]}`. The exit code is 0 when nothing failed, 1 when something did, 64 for a wrong flag. Run it with the environment variables the server has: it reads its own environment.

| Level | Means | Exit code |
| --- | --- | --- |
| `ok` | fine | 0 |
| `warning` | it works, and the operator will want to know | 0 |
| `failed` | it does not work: the server does not start, or the database cannot be used | 1 |
| `skipped` | not looked at, because an earlier check stopped it | as the others |

**What a start refuses.** The server stops at the first wrong setting; the doctor reads each as the server does and reports them all: `REDDINGTON_ADDR` (and whether it is an address of this machine alone, which the server requires outside a container), `REDDINGTON_AUTH_FILE`, `REDDINGTON_WORKER` and `REDDINGTON_WORKERS`, the sandbox variables, the harness file and variables, and the limits (`REDDINGTON_STREAM_*` and the others of `src/ops_guard.rs`). Two things that stop no start are warnings: `REDDINGTON_WORKER=external` (runs wait until a `reddington worker` process is there), and listening on every interface with no members file.

**The database file.**

| The file | Said | Then |
| --- | --- | --- |
| is not there | warning; it is not created | the checks on it are skipped |
| is not a database, or cannot be read | failed | skipped |
| has a newer layout than this binary reads | failed | skipped |
| has an older layout | warning: the server brings it up to date when it starts; make a backup first | skipped: it is not opened, so not changed |
| has this binary's layout | ok | opened, and the self-check is run on it |

**The self-check** is the same list **Run Self-Check** in System Health shows and `POST /api/system/self-check` answers. Phase 178 adds to it: `database_integrity` (SQLite's `quick_check`), `model_providers` (no enabled provider, or an enabled one whose `api_key_env` names a variable that is not set), `credential_profiles` (a profile whose variable is not set) and `dead_letters` (failed runs with status `open`). The last three end in a warning, never in a failure. Each check has a `level`, and a `fix` where there is something to do; in the Studio a warning is drawn as `WARN` with its fix under it.

**The write check, and why the doctor is not read-only.** A database of this binary's layout is opened as the server opens it (`SqliteStore::open`), and `database_write` proves that the file can be written by writing to it: one transaction, taken for writing at once, makes a scratch table named `reddington_self_check`, writes a row, reads it, drops the table and commits. Nothing is left, and the file has been written.

| What happens | Result |
| --- | --- |
| the check fails at any step (the disk is full) | the transaction is rolled back; nothing is left |
| the process is stopped half-way | nothing was committed; nothing is left |
| two checks at the same moment (the command beside **Run Self-Check**) | the second waits for the first, up to three seconds |
| something is already named `reddington_self_check` (table, view, index, trigger; any letter case) | failed: it is left as it is, and no write is tried |

Only the names of variables appear, never what they hold; a report that held something shaped like a secret would not be printed.

## Phase 177: a schedule that fires once, a length of time after it is set

`ScheduleSpec::After`, `relative_ms` and `one_shot_due` in `src/workflow_nodes.rs`; the two places a trigger's next run is set in `src/studio_triggers.rs`; `next_due` in `src/workspace_routines.rs`. No workflow schema change and no SQLite change.

Beside `at:2027-01-05T09:00:00Z`, which names the moment, a schedule line may name a length of time:

| Line | Fires |
| --- | --- |
| `in:90s` | once, 90 seconds after the line is set |
| `in:30m` | once, 30 minutes after |
| `in:2h` | once, 2 hours after |
| `in:1d` | once, a day after |

One unit (`s`, `m`, `h`, `d`), a whole number, from 1 second to 365 days. It goes where `at:` goes: the schedule of a trigger node and the schedule of a routine.

"Set" is the moment the line comes to stand on a trigger or a routine that is on:

| What happens | The time |
| --- | --- |
| the workflow's triggers are registered with the line for the first time; the line is changed to it; a routine is created with it | counts from now |
| the same line is saved or registered again; the trigger or routine is changed without changing the line | stays as it stands |
| the trigger or routine is turned off | none while off |
| it is turned on again | counts from now |
| it fires | none: `no further run`, also when the same line is saved again |
| a routine is run by hand before its time | stays as it stands |

So a workflow saved ten times in an hour with `in:30m` still fires thirty minutes after the first registration, and one that has fired is not started again by a save. To run it once more, turn the trigger off and on, or write another length.

The trigger list reads `once, 30m after it was set · next 2027-01-05T09:30:00Z`; the canvas badge reads `ONCE • in 30m`.

A time zone before the line is refused (`TZ=America/Sao_Paulo in:30m`), in the editor and by the server, and a workflow's own `time_zone` is not written before it. A line that is not a length (`in:soon`, `in:1h30m`, `in:0m`, `in:366d`) is refused when the workflow or the routine is saved.

The time itself is the trigger's or routine's next run time in the database; the line stays `in:30m`. A missed time (the server was down) fires when the server is back, as with `at:`.

## Phase 176: several runs are replayed by one call

`src/runs_replay_api.rs`, `replayFailed` in `web/trigger-runtime.js`. No workflow schema change and no SQLite change.

`POST /api/runs/{id}/replay` starts a new run with the input and the revision of an earlier one. One call does that for several:

```
POST /api/runs/replay
Content-Type: application/json

{"run_ids": [12, 15, 19, 400]}
```

```json
{
  "replayed": [
    {"run_id": 12, "new_run_id": 31, "revision": 3},
    {"run_id": 19, "new_run_id": 32, "revision": 3}
  ],
  "refused": [
    {"run_id": 15, "error": "conflict", "message": "finish or cancel the source run before replay"},
    {"run_id": 400, "error": "not_found", "message": "Resource not found"}
  ]
}
```

Each run is replayed on its own, in the order asked, and each list is in that order. A run in `refused` has the `error` and `message` that its own replay would have answered with:

| The run | `error` |
| --- | --- |
| no run with that number | `not_found` |
| still queued, running or waiting on a person; past its keep time; continued from a checkpoint | `conflict` |
| the queue has no room left | `capacity` |

| The call | Answer |
| --- | --- |
| 1 to 50 run numbers, each once | 200, the two lists (both may be empty of one kind) |
| no run, more than 50, a run twice, not run numbers, another field, not JSON | 400, nothing is replayed |
| a body over 16 KiB | 413 |
| members are set up and the caller is not signed in / is a viewer | 401 / 403 |

With MCP supervision on, the call takes the operator's sign-in, as the replay of one run does. Anyone else is refused whole with 403: no run is admitted, and the plain replay is not taken in its place.

**The call is not idempotent.** Nothing remembers it: sent again, it replays the runs again, and each replay repeats what its steps do outside. After an answer that did not arrive, read the run history (`GET /api/runs/history`) to see which runs started before sending anything again.

The button sends one call at a time (it reads **Replaying…** and is off while one is on its way) and the page never repeats the call by itself. When no clear answer comes back, it reads the list again and says that some of the runs may have been replayed, instead of reporting a failure as if nothing had happened.

In the Studio, **Triggers & Run History** has **Replay failed runs shown (n)** beside **Compare Runs**. It counts the failed runs in the list (state `dead_letter`; a run a person cancelled is not one), asks once, replays the oldest 50 of them and reloads the list. The message says how many were replayed and, for each that was not, why. Narrow the list first (status, workflow, start time) to choose which runs it takes.

## Phase 175: a wait is ended before its time by a call

`resume_wait` in `src/workflow_wait.rs`, the route in `src/workflow_wait_api.rs`, `renderWaits` in `web/editor.js`, `wait` in `src/n8n_convert.rs`. No workflow schema change and no SQLite change.

A `wait` step sleeps until its time comes. While it sleeps, one call ends the wait and the run carries on from there:

```
POST /api/runs/{id}/waits/{node_id}/resume
Content-Type: application/json

{"paid": true, "amount": 12.5}
```

The body is any JSON up to 64 KiB, or nothing. The answer is the run. The wait step hands on what it was given and, beside it:

```json
"resumed": {"by": "call", "at_ms": 1798478215158, "body": {"paid": true, "amount": 12.5}}
```

so a later step reads `{{input.resumed.body.amount}}`, and a `condition` on `["resumed", "by"]` tells a wait that a call ended from one whose time came (which has no `resumed`). With no body, `body` is `null`.

| The call | Answer |
| --- | --- |
| the step is a wait and is sleeping, in a run that is running | 200, the run; event `step.wait_resumed` |
| the step is not a wait, is not reached yet, has ended (by its time or by an earlier call), or the run is cancelled, over, or waiting on a person in another branch | 409, nothing changes |
| the wait's time has come (the server's clock is at or past the step's `wake_ms`), also when no worker has ended the wait yet | 409, nothing changes; the wait ends by its time, without `resumed` |
| no run with that number | 404 |
| the body is not JSON, or the step id is not an id | 400, the wait goes on waiting |
| the body is larger than 64 KiB | 413 |
| members are set up and the caller is not signed in / is a viewer | 401 / 403 |

Of several calls at the same moment exactly one is taken; the others answer 409. The check and the change are one transaction, the same conditions under which the wait's own time lets it go on, so the step that follows runs once.

**The wait's time comes first.** The worker ends a wait whose time has come the next time it looks (`wake_ms <= now`), which may be late: the worker is busy, or stopped. A call does not use that gap. It is taken while `now < wake_ms` and refused from `wake_ms` on, so at no instant can both the call and the time end the same wait, and a call that arrives after the time cannot put its body into a run whose wait was over by the clock. The run then goes on as any wait that ended by its time: event `step.wait_elapsed`, no `resumed`.

In the Studio, each step under **Sleeping steps** in the run panel has **Resume now**, which makes this call with an empty object.

### n8n's Wait on a webhook

A Wait node with `resume: "webhook"` becomes a `wait` node that this call ends. Its length is n8n's own limit (`limitWaitTime` with `resumeAmount` and `resumeUnit`) when that is a length of time of 24 hours or less, and 24 hours otherwise, with a note. The report says that the address is not n8n's resume URL and takes an editor's key, and that the run carries on at the end of the wait when no call comes.

## Phase 174: a form asks for a number, a date and an e-mail address

`FieldType` and `typed_value` in `src/workflow_human_input.rs`; `form_fields`, `form_page` and `form_trigger` in `src/n8n_convert.rs`; `web/human-input-studio.js` and `web/app-runner.js`. No workflow schema change: a document that uses the new types is refused by an older runtime as an unknown field type.

A `human_input` field's `field_type` is one of:

| `field_type` | What is asked | What the node hands on in `values` |
| --- | --- | --- |
| `text`, `textarea` | a line or several of text | the text |
| `select` | one of `options` | the option |
| `boolean` | a tick | `true` or `false` |
| `number` | a number: `12`, `-0.5`, `1e3`, sent as a number or as text | the number; `null` when optional and left empty |
| `date` | a day that exists, written `YYYY-MM-DD` | the day as text; an empty text when optional and left empty |
| `email` | one address, `name@domain` | the address; an empty text when optional and left empty |

The server checks the answer when it is sent to `POST /api/human-tasks/{id}/respond`, whoever sends it, and answers 400 with the field's key: `field amount must be a number`, `field due must be a date written YYYY-MM-DD`, `field contact must be an e-mail address`, `missing required field amount`. A refused answer leaves the form open. A `default_value` that is not of the field's type is refused when the workflow is saved. There is no password type: the answer to a form is kept in the run.

In the node editor the three types are in the **Type** list of a field. The response form in the Studio uses the browser's number, date and address fields for them.

### n8n's forms

| In the n8n export | Becomes |
| --- | --- |
| Wait node with **Resume: On Form Submitted** | a `human_input` node with the same questions |
| Form node, **Next Form Page** | a `human_input` node with the same questions |
| Form node, **Form Ending** | a placeholder that passes its input on, listed in the report, as before |
| Form Trigger | a manual trigger; the report gives an input schema to publish the workflow with as a form app |

Text, textarea, number, date, e-mail, dropdown and radio fields are carried; a dropdown that took several choices takes one. A password, a file, a hidden field, custom HTML and checkboxes are left out, and the report says how many. Each answer is under `values` by a key made from the field's label (`Deliver on` becomes `deliver_on`; a second `Plan` becomes `plan_2`), and the report lists the keys. The converted form is answered in the Studio, not on a public page.

### The published form

The page at `/app/{slug}` of a workflow published in `form` mode draws one field for each entry of the app's input schema. As a list, `{"fields": [{"name": "quantity", "label": "Quantity", "type": "number", "required": true}, {"name": "size", "type": "select", "options": ["S", "M"], "required": false}]}`: `type` is `text` (the default), `number`, `boolean`, `date`, `email` or `select`. As a JSON Schema, `{"properties": {"day": {"type": "string", "format": "date"}, "size": {"enum": ["S", "M"]}}, "required": ["day"]}`: `format` `date` or `email` and `enum` choose the field, and `required` lists what must be filled. These are checked by the browser; the server does not check a published form's answers against the schema.

## Phase 173: the Studio's own streams wait for their reader only so long

Three streams of the Studio waited for their reader without a limit: the one that shows a run's text on the canvas (`GET /api/runs/{id}/tokens/stream`), and the last event of a chat stream and of an Arena stream. A tab that stays connected and stops reading held the task that writes its stream, and for the canvas its place among the readers of the run's live text, for as long as it stayed. They now wait as the streams of published workflows and webhooks do (Phase 169).

| Stream | While text is written | Its last event |
| --- | --- | --- |
| A run's text on the canvas | waits for room, `REDDINGTON_STREAM_READER_WAIT_SECS` in all | `end`, within what is left of that wait; not sent after an event that was not taken |
| Chat (`/api/chat/sessions/{id}/messages/stream`) | never waits (as before: a reader that does not keep up misses text) | `done` or `error`, within the wait; the reply is stored first |
| Arena (`/api/arena/run/stream`) | never waits (as before) | `done` or `error`, within the wait; the comparison is stored first |

A reader given up on can still read what was queued for it, and then the connection ends. The run goes on, and a new stream of the same run starts with its text so far. `GET /api/system/health` counts each reader given up on under `protection.counters.streams_stalled`; a reader who hangs up is not one.

Nothing waits while there is room for what is written: a reader who opens a stream and reads it a minute later gets all of it. The wait is spent only while the queue is full, and is not renewed by a reader who takes an event now and then.

## Phase 172: a step waits as long as its model provider asked

`asked_wait_ms` in `integrations/openai_chat.py`, `refusal` in `src/workflow_model.rs`, `Failure::Throttled` in `src/ports.rs`, `retry_plan` and `planned_label` in `src/workflow_resilience.rs`, and the retry in `fail_as` (`src/sqlite.rs`). No workflow schema change and nothing to set on a node.

A provider that is over its limit says so with status 429 (or 503) and usually says how long to wait. The step that made the call is retried as any failed step is, and now not before that time:

| The provider's answer | The step is tried again |
| --- | --- |
| 429 or 503 with `Retry-After: 20` | 20 s after the failure |
| 429 or 503 with `retry-after-ms: 1500` (it wins over `Retry-After` beside it) | 2 s after: whole seconds, rounded up |
| 429 or 503 with `Retry-After:` a date | at that date |
| a wait of five minutes (300 s) | 300 s after: the longest a step waits |
| a wait longer than five minutes (301 s, 900 s, a day) | never: the step fails at once and says so |
| a wait that would not end before the run's `limits.max_seconds` | never: the step fails at once and says so |
| 429 or 503 with no such line, or one that cannot be read, or a date already past | after the node's own delay (100 ms, then 200 ms, or `retry.backoff_ms`) |
| any other status, whatever it says about waiting | after the node's own delay |

The wait is never shorter than the node's own delay and never shorter than what the provider asked: it is kept whole, or the step is not tried again. It adds no attempt: a node with `"retry": {"max_retries": 0}` is not retried, and the third attempt of a node without `retry` is the last.

A step that is not tried again has failed as any step does after its last attempt: it takes its `on_error` path if the node has one, and otherwise the run ends in the dead-letter queue, from where a person can start it again once the provider's time has passed. Nothing starts it again by itself. Its failure reads `transient: the provider asked for 900 s before another call, longer than the 300 s a step waits; not tried again`, or `transient: the provider asked for 30 s before another call, and the run's time ends before that; not tried again`. A wait of more than 4294967295 s is shown as that number.

While a step waits, `GET /api/runs/{id}` shows it `ready` with `failure: "transient: the provider asked for 20 s before another call; scheduled 20 s after this one"` (what was received, then what was scheduled: the two differ when the node's own delay is the longer), and `GET /api/runs/{id}/events` has a `step.retry_scheduled` event whose `wake_ms` is the time the step is due again (every retry's event carries it, whoever asked for the wait). The run's event list in the Studio shows that time as **Next try**. Cancelling the run ends the wait.

What waits is the step, not a worker: the step goes back to the queue with the time it is due, and workers go on with other steps and other runs meanwhile. Another step or another run that calls the same provider is not held back by this; it finds out for itself.

## Phase 171: copies and a reply address on an e-mail; n8n's Send Email node

`src/notify_email.rs` (`addresses`, `everyone`, `reply_address`), `src/workflow_notify.rs` (`email_envelope`), `integrations/smtp_send.py`, and `send_email` in `src/n8n_convert.rs`. No workflow schema change.

```json
{ "id": "tell", "kind": "notify", "notify": {
    "channel": "email", "title": "Order {{input.order}} paid", "message": "Hello {{input.name}}.",
    "email_from": "shop@example.com", "email_to": "{{input.email}}",
    "email_cc": "team@example.com", "email_bcc": "audit@example.com",
    "email_reply_to": "help@example.com",
    "smtp_url_env": "SMTP_URL", "dry_run": false } }
```

| Line | Who | In the message |
| --- | --- | --- |
| `email_to` | at least one address | `To` |
| `email_cc` | none or more | `Cc` |
| `email_bcc` | none or more | nowhere: only the mail server is told |
| `email_reply_to` | none or one | `Reply-To` |

A step's output names who the message was from and to, its copies and its reply address under `payload`, and not who got a hidden copy: what a node hands on can be the answer a caller from outside gets (a published workflow, a webhook, a workflow that calls this one). The hidden addresses are in the notification's record, read with `GET /api/notifications` by someone signed in, and in the preview of the node editor's **Test**.

To, Cc and Bcc together name ten addresses at most. An address named twice gets one copy, under the first line that names it: one named in To and in Bcc is not hidden. A line whose `{{...}}` come out empty names nobody. What a run's input puts into a line must be plain addresses, and cannot add a header.

An n8n export with a Send Email node converts to such a node:

| In n8n | Here |
| --- | --- |
| From, To, Cc, Bcc, Reply To | the lines above; names beside addresses (`Ana <ana@example.com>`) are left out and the report says so |
| Subject, Text | title, message |
| HTML, attachments | not carried; named in the report |
| the SMTP credential | not in the export: the node reads `N8N_SMTP_URL` and is a dry run until the operator sets it |
| "Send and wait for response" | not converted: a pass-through node, named in the report |

## Phase 170: an OpenAI-shaped request that is safe to send again

`src/published_apps_api.rs` (`admit_openai`, `mark_replayed`); the storage is Phase 163's (`submit_published_request` in `src/published_apps.rs`).

An OpenAI client library sends a request again when it gets no answer. With a key the second one starts nothing:

```bash
KEY=$(uuidgen)
curl -sS -D - "$BASE/v1/chat/completions" -H 'Content-Type: application/json' -H "Idempotency-Key: $KEY" \
  -d '{"model":"reddington/orders","messages":[{"role":"user","content":"order 17"}]}'   # starts a run
curl -sS -D - "$BASE/v1/chat/completions" -H 'Content-Type: application/json' -H "Idempotency-Key: $KEY" \
  -d '{"model":"reddington/orders","messages":[{"role":"user","content":"order 17"}]}'   # the same completion; Idempotent-Replayed: true
```

| Sent again with | Answer |
| --- | --- |
| the same key and messages | the object of the first request: same `id`, `created`, text and usage; `Idempotent-Replayed: true` |
| the same, with `stream: true` | a stream of the same object: the stored answer in one piece, or what is still being written |
| the same key and messages, to the other OpenAI-shaped endpoint | the same run, in that endpoint's shape |
| the same key, other messages (or the workflow's own endpoint) | 409, nothing started |
| a key that is empty, longer than 255, or not visible ASCII | 400, nothing started |
| no key | a new run each time, as before |

The key is kept as Phase 163 keeps it: hashed, under the publication and the sign-in it asks for, for as long as the run is kept.

## Phase 169: a published workflow and a webhook answer while the model writes

Two callers that used to wait for the whole answer can now read it as it is written.

**The workflow's own endpoint.** Send `Accept: text/event-stream` to `POST /api/run/{slug}`:

```
event: run
data: {"run_id":41,"slug":"support"}

event: text
data: {"text":"The quick answer "}

event: text
data: {"text":"arrives one word at a time."}

event: done
data: {"ok":true,"slug":"support","run_id":41,"status":"succeeded","output":"The quick answer arrives one word at a time.","duration_ms":1653}
```

**A webhook.** In the trigger's editor choose **Answer the caller: as a stream, while the model writes the answer** (`"response_mode": "stream"`). The events are the same; `run` carries `run_id` and `registration_id`, and `done` carries the summary a webhook answers with by default.

| Event | When | Data |
| --- | --- | --- |
| `run` | the run is queued | its id |
| `text` | a piece of the answer may be sent | `text` |
| `done` | the run succeeded | what a caller who waits reads |
| `error` | the run gave no answer, or its answer is not what was sent | `error.code` (`run_failed`, `run_unfinished`, `answer_changed`, `run_unreadable`), `error.message`, `run_id` |

Rules that hold for both, and for `stream: true` on the OpenAI-compatible endpoints:

- The `text` events together are the answer as text (a structured output as JSON); `done` has it in its own form.
- Text is sent while it is written only when the workflow ends in one `llm` node that writes `reply`, with no output schema and no branch in the workflow. Otherwise the answer comes in one `text` event when the run ends.
- Only whole words are sent, redacted as the stored answer is. What was sent is never taken back, so a stream whose sent text is not how the stored answer begins ends with `error` and never with `done`.
- A request that is not let in is refused as JSON with its usual status, before any event.
- A caller who hangs up does not stop the run. It is counted, and a webhook's history records it.
- A caller who stays connected and stops reading is treated as one who hung up, after a wait. A stream holds eight events its caller has not read (`Outlet` in `src/published_apps_api.rs`); when that is full its writer waits for room, `REDDINGTON_STREAM_READER_WAIT_SECS` in all (30 by default, counted over the whole stream). Then nothing more is written: what was queued can be read and the stream ends without `done` (without `[DONE]` on the OpenAI-shaped endpoints). The call is counted and the history written when the run has ended, before the last events and whether or not they can be delivered. `protection.counters.streams_stalled` in `GET /api/system/health` counts such streams.

| The caller | What they read | The run | Counted, and in a webhook's history |
| --- | --- | --- | --- |
| reads to the end | `run`, `text`…, `done` or `error` | ends as it ends | once, when the run has ended |
| hangs up | what came before | goes on | once, when the run has ended |
| stays and stops reading | what was queued, then the end of the stream with no `done` | goes on | once, when the run has ended |

The hosted page `/app/{slug}` asks for the stream in chat mode and shows the answer growing; a form app is as before.

## Phase 168: one time zone for a whole workflow

`src/workflow_zone.rs`, `clock`, `vars_for_run` and `vars_for_workflow` in `src/workspace_vars.rs`, `upsert_trigger_registration` in `src/studio_triggers.rs`, `transform` in `src/workflow_transform.rs`.

```json
{"schema_version": 29, "id": "morning-report", "name": "Morning report", "time_zone": "America/Sao_Paulo",
 "nodes": [{"id": "start", "kind": "trigger", "trigger": {"trigger_type": "schedule", "schedule": "0 9 * * MON-FRI"}},
           {"id": "title", "kind": "transform", "transform": {"operation": "template", "output_field": "title",
            "template": "Report of {{$today}}, written at {{$now | date: \"HH:mm\"}}"}}],
 "edges": [{"from": "start", "from_port": "main", "to": "title", "to_port": "main"}]}
```

`time_zone` is a zone name or a fixed offset (`UTC`, `-03:00`, `Europe/Lisbon`). Without it the workflow reads the clock in UTC.

| What follows the workflow's zone | Where it names its own instead | Which zone it reads |
| --- | --- | --- |
| A schedule of the workflow's triggers (`0 9 * * *`, `@daily`, `at:2027-03-05T09:00`) | a line that starts with `TZ=` or `CRON_TZ=`; `@every` and `interval:` follow no clock | the one the workflow had when its triggers were registered; the registered line shows it |
| `{{$now}}` and `{{$today}}` in a text a step fills in | `{{$now \| date_in: "Asia/Tokyo"}}` | the one of the revision the step's run was started with |
| A date operation of a `transform` step (`date_now`, `date_format`, `date_add`, `date_diff`, `date_extract`, `date_round`) | `utc_offset` on the step | the same as `$now` |

`{{$now}}` is the same instant in either case, written with the zone's offset (`2027-01-04T06:00:00.000-03:00` instead of `…09:00:00.000Z`); `{{$today}}` is the date on that clock. A schedule is registered with the zone written into its line, so the Trigger Inspector shows the line that is used, and a line given to a registration later takes the zone the workflow had when it was registered.

**A run keeps its clock.** A step reads the zone of the revision its run was started with, the same revision it reads its nodes from. Saving a revision in another zone while a run is under way, or waiting for a person, a timer or a retry, does not move that run: its later steps write on the clock its first step did. A replay runs the revision of the run it replays, so it reads that revision's zone too, also when the workflow has since been saved in another or in none. A run started after the save is on the new revision and reads the new zone. What is kept is the zone, not the moment: `{{$now}}` is the instant the step reads it.

The expression preview has no run in hand (it borrows the latest run's data to show an example): it reads the zone of the newest revision, the one a run started now would read.

The zone is read from the system's zone database, as a schedule's `TZ=` is. A name the host cannot read is refused when the workflow is saved; if the database goes missing afterwards, a step of that workflow that fills in a text or works on a date stops with the reason instead of writing a time on another clock. A fixed offset needs no database.

## Phase 167: what a node has under its settings

`src/workflow_node_notes.rs`, `src/workflow_resilience.rs` (`MAX_RETRIES`, `MAX_BACKOFF_MS`), `node_settings` in `src/n8n_convert.rs`.

```json
{"id": "charge", "kind": "http", "http": {"method": "POST", "url": "https://api.example/charge"},
 "retry": {"max_retries": 4, "backoff_ms": 2000}, "on_error": "route_error",
 "notes": "Charges the card. PAYMENTS_API_KEY is read from the environment.", "notes_in_flow": true}
```

| n8n, under a node's Settings | Here |
| --- | --- |
| Retry On Fail, Max Tries (2 to 5), Wait Between Tries (0 to 5000 ms) | `retry.max_retries` 0 to 4 (attempts are one more), `retry.backoff_ms` 0 to 5000 |
| On Error: stop, continue, continue with an error output | `on_error`: `fail`, `continue`, `route_error` (the `error` port) |
| Notes, Display Note in Flow | `notes`, `notes_in_flow` |
| Always Output Data | no equivalent: there is no list of items that can come out empty; a step hands on one payload |
| Execute Once | no equivalent: there is no list of items to take the first of; a step runs once, on the whole payload |

A note is for people: a run does not read it, and it is not part of any step's input or output. It is stored with the workflow and leaves with its exports, so it is refused when it looks like it holds a credential; name the environment variable instead. The last two rows are gaps, not equivalents: a step carries one payload instead of a list of items (see "Item model" in `docs/PARITY_MATRIX.md`), so neither setting can be offered until that exists. A workflow that relied on Execute Once to take the first of several items takes that item with a `transform` step here, and the converter says so in its report. An n8n error output is not converted into an `error` branch either. For these reasons the matrix row for per-node settings is `Partial`.

## Phase 166: a webhook whose callers sign the time with the body

`src/webhook_options.rs` (`SignedTime`, `timed_signature_matches`, `SIGNED_TIME_TOLERANCE_S`), `authorize_webhook` in `src/studio_triggers.rs`.

```json
{"trigger_type": "webhook", "path": "payments", "method": "POST", "secret_env": "PAYMENTS_SIGNING_SECRET",
 "options": {"auth": "signature", "signature_time": "stripe"}}
```

| `signature_time` | Headers | What is signed |
| --- | --- | --- |
| (unset) | `X-Hub-Signature-256`, or `signature_header` | the body (Phase 164) |
| `stripe` | `Stripe-Signature: t=<seconds>,v1=<hex>` | `<t>.<body>` |
| `slack` | `X-Slack-Request-Timestamp: <seconds>` and `X-Slack-Signature: v0=<hex>` | `v0:<t>:<body>` |

```bash
BODY='{"id":"evt_1"}'
T=$(date +%s)
SIG=$(printf '%s.%s' "$T" "$BODY" | openssl dgst -sha256 -hmac "$PAYMENTS_SIGNING_SECRET" | sed 's/^.* //')
curl -X POST "$BASE/api/webhooks/payments" -H 'Content-Type: application/json' \
  -H "Stripe-Signature: t=$T,v1=$SIG" -d "$BODY"
```

The call is let in when the time is within 300 seconds of the server's clock, either way, and the signature is the HMAC-SHA256 of the time and the body under the value of `secret_env`. Which form a trigger takes is the trigger's to say: a call cannot choose the body-only check by sending the other header. Within the five minutes the same call is let in again if it is sent again; a workflow that must act once per event still has to refuse an event id it has seen. The server's clock has to be right: a clock more than five minutes off refuses every call.

## Phase 164: a webhook whose callers sign the body

`src/webhook_options.rs` (`WebhookAuth::Signature`, `signature_matches`), `authorize_webhook` in `src/studio_triggers.rs`, and the handler in `src/studio_triggers_api.rs`.

```json
{"trigger_type": "webhook", "path": "orders", "method": "POST", "secret_env": "ORDERS_SIGNING_SECRET",
 "options": {"auth": "signature", "signature_header": "X-Shopify-Hmac-Sha256"}}
```

```bash
BODY='{"order":7}'
SIG=$(printf '%s' "$BODY" | openssl dgst -sha256 -hmac "$ORDERS_SIGNING_SECRET" | sed 's/^.* //')
curl -X POST "$BASE/api/webhooks/orders" -H 'Content-Type: application/json' \
  -H "X-Hub-Signature-256: sha256=$SIG" -d "$BODY"
```

| Sender | `signature_header` | What it sends |
| --- | --- | --- |
| GitHub, and services that follow it | (leave empty) | `X-Hub-Signature-256: sha256=<hex>` |
| Shopify | `X-Shopify-Hmac-Sha256` | base64 |
| anything that signs the body with HMAC-SHA256 | its header | hex or base64, with or without `sha256=` |

What is signed is the body as it was sent, byte for byte: a sender that signs the URL (as Twilio does) is not covered, and neither is SHA-1; for a time signed with the body, as Stripe and Slack do, see Phase 166. Without that, nothing ties a signature to a time, so a call that was let in is let in again if it is sent again unchanged; where that matters, add `allowed_ips`, or have the workflow refuse an event id it has seen. A webhook that takes files cannot use this sign-in, because such a body is read only once the caller is known.

## Phase 163: a published request that is safe to send again

`src/published_apps.rs` (`submit_published_request`, `published_idempotency_key`), `src/published_apps_api.rs`, and the `submit` handler in `src/main.rs`.

A caller that got no answer cannot know whether the run was started. With a key it can send the request again:

```bash
KEY=$(uuidgen)
curl -sS -D - "$BASE/api/run/orders" -H 'Content-Type: application/json' \
  -H "Idempotency-Key: $KEY" -d '{"prompt":"order 17"}'      # starts a run
curl -sS -D - "$BASE/api/run/orders" -H 'Content-Type: application/json' \
  -H "Idempotency-Key: $KEY" -d '{"prompt":"order 17"}'      # the same run; Idempotent-Replayed: true
```

| Sent again with | Answer |
| --- | --- |
| the same key and input | the run of the first request (waited for if it is still going), `Idempotent-Replayed: true` |
| the same key, another input | 409, nothing started |
| another key, or none | a new run |
| a key that is empty, longer than 255, or not visible ASCII | 400, nothing started |

The key belongs to the publication, and is never stored as sent. What is stored, and where:

| Started by | `runs.idempotency_key` | `runs.idempotency_domain` |
| --- | --- | --- |
| the run API, a trigger, a continuation, an MCP tool call | an id (letters, digits, `-`, `_`) | empty |
| a published request | `p:` and 40 hex digits: a hash of the publication, the name of the variable its sign-in reads (or none) and the caller's key | `published:<publication id>:<when it was first published>` |

Admission (`submit_run` in `src/sqlite.rs`) takes an id only where no domain is given and the `p:` shape only where one is, and answers a key only with a run whose domain is the one asking; the same text held another way is a 409. So neither side can name the other's runs, whatever text it sends. A publication keeps its keys when its slug changes or it is switched off and on; it loses them when the sign-in it asks for changes (a run admitted while it was open is not handed to whoever signs in later) and when it is removed and made again. It is known for as long as its run is kept (`run_keep`, the retention of run content): after that the same key is refused or starts a new run. The publication's own bearer key is asked for every time, also for a request sent again. Each request counts in the publication's invocations, whether it started a run or not.

`POST /api/runs` reads the same header as its `idempotency_key` field (64 characters of letters, digits, `-` and `_`, kept as sent).

## Phase 162: a monthly limit that stops model calls

`src/studio_budget.rs` (`month_left`, `month_metered_cost`), `src/run_limits.rs` (`LimitKind::MonthBudget`), and the step claim in `src/sqlite.rs`.

```bash
curl -s -X PUT "$BASE/api/workspaces/default/budget" -H 'Content-Type: application/json' \
  -d '{"monthly_limit_usd": 25, "warn_at_pct": 80, "enforce": true}'
curl -s "$BASE/api/analytics/costs?workspace_id=default"   # month_metered_cost_usd, budget_blocked
```

| Setting | What happens at the limit |
| --- | --- |
| `enforce` never set, or `false` | Nothing is stopped; the status says `exceeded` (as before) |
| `enforce` left out of a later save (or `null`) | The switch stays as it was; only `false` turns it off |
| `enforce: true`, limit above zero | A step that calls models is not started: failure `run_limit_month_budget`, the run ends as a dead letter (and is in the dead-letter queue, from where it can be replayed once the limit is raised or the month has turned) |
| `enforce: true`, limit `0` | No limit |

What is counted: every model call a step of the workspace's workflows made that reached a provider, at that provider's price per million tokens, tokens estimated at four characters each, in the current calendar month (UTC). A spend is counted in the month it was written in (when the step's attempt ended), whenever its run began: a run that began last month, waited, and calls a model this month spends this month's limit. Local providers cost nothing. The older figure "this month" on the same panel is estimated once per step from its output and can differ; `month_metered_cost_usd` is the one the limit is held against, and with `enforce` on the status (`ok`, `warn`, `exceeded`) and the bar follow it too.

The limit is looked at when a step is handed out, and again before each further call of the same step against what that step itself has spent. Steps running at the same time do not see each other's spend until they end, so the month can end above the limit by what those steps spent.

## Phase 161: workflows as files and the audit log, from a shell

`src/admin_cli.rs`. The three commands open the SQLite file named by `REDDINGTON_DB` (or the data directory), as `reddington run` does, and work with or without a server on the same file. They print JSON on standard output; errors go to standard error.

| Command | What it does |
| --- | --- |
| `reddington export ID [--revision N] [--out FILE]` | The bundle of **Export JSON** (`GET /api/workflows/{id}/export`), printed or written to FILE |
| `reddington export --all [--workspace ID] --out DIR` | One `<id>.json` per workflow, of every workspace or of one; DIR is created |
| `reddington import FILE... [--workspace ID] [--replace]` | Takes bundles, `{"workflow": ...}` and plain documents in |
| `reddington audit [--workspace ID] [--entity TYPE] [--action ACTION] [--actor ID] [--search TEXT] [--limit N] [--format json\|csv]` | The audit log, newest first (100 events, at most 500) |

| Exit status | Meaning |
| --- | --- |
| `0` | Done |
| `1` | Part of it was not done: a workflow refused by `export --all`, or an import that failed after earlier files were written. The output lists both. |
| `64` | Nothing was done: a wrong word, an unknown workflow or workspace, a file that is not a workflow, secret material in a document |

Import, in order:

1. Every file is read (2 MiB each, 256 files) and checked: it is a workflow document of a schema this runtime reads, and holds no raw secret material. One bad file and nothing is written.
2. `--workspace` is looked up.
3. Each document is written. Without `--replace`: a new workflow, in the workspace asked for (or `default`); if its id is taken it gets a free one (`flow`, `flow-2`, …) and the report says `renamed_from`. With `--replace`: the next revision of the workflow that has its id, which stays in its workspace; a document equal to the stored one writes nothing (`unchanged`).

```sh
reddington export --all --out workflows/ && git -C workflows add -A && git -C workflows commit -m "workflows"
REDDINGTON_DB=/srv/other/workflows.sqlite reddington import workflows/*.json --replace
reddington audit --actor cli --format csv
```

`export --all` does not remove the file of a workflow that no longer exists.

An import registers no trigger, as the Studio's own import does not: the webhook path or schedule of an imported workflow starts when its triggers are registered in the Studio (**Triggers** → register). A registration made before `--replace` keeps the path and schedule it had until it is registered again; what it starts is the newest revision.

## Phase 160: the list of runs, narrowed by the database

`GET /api/runs/history` (`src/studio_triggers.rs`, `HistoryQuery`). Every filter is part of the SQL query; a page is the newest runs that match.

| Query | Meaning |
| --- | --- |
| `workspace_id` | Runs of workflows of that workspace |
| `workflow_id` | Runs of one workflow |
| `status` | `succeeded`, `failed` (dead letter or cancelled), `queued`, `running`, `waiting_human`, `dead_letter`, `cancelled`, `all` |
| `trigger_type` | The run's source: `manual`, `webhook`, `schedule`, `api`, `mcp`, … |
| `started_after` | Started at or after this instant: milliseconds, or `2027-01-05`, `2027-01-05T09:00:00Z`, `2027-01-05T09:00-03:00` |
| `started_before` | Started before this instant |
| `before` | Only runs older than this run id (the last of the page before) |
| `limit` | 1–100, 40 when not given |

```bash
curl -s "$BASE/api/runs/history?status=failed&started_after=2027-01-01&limit=20"
curl -s "$BASE/api/runs/history?status=failed&started_after=2027-01-01&limit=20&before=4123"
```

In the Studio: **Triggers** → Run History. The date fields are on the browser's clock; the list shows UTC.

## Phase 159: a workflow's steps read its own workspace, or none

Nothing to set. A step reads variables, credential profiles, files, tables, the cache and knowledge of the workspace its workflow is saved in.

- **A draft** that was never saved is previewed with the workspace the editor is showing; if none is named, the default workspace.
- **A saved workflow** is previewed and run with its own workspace, whichever workspace the editor is showing.
- **A workflow whose workspace cannot be read** (a damaged database) is not run with the default workspace in its place: its step is not settled, and the run ends in the dead-letter queue. The server's log says `worker could not settle a … step`.

## Phase 158: email from a notify node

No workflow schema change. The channel is in `src/workflow_notify.rs`, the envelope in `src/notify_email.rs`, and the message is handed over by `integrations/smtp_send.py`.

```json
{ "id": "tell", "kind": "notify", "notify": {
    "channel": "email",
    "title": "Order {{input.order}} paid",
    "message": "Hello {{input.name}},\nyour order is on its way.",
    "email_from": "shop@example.com",
    "email_to": "ops@example.com, {{input.email}}",
    "smtp_url_env": "SMTP_URL",
    "dry_run": false } }
```

In the editor: channel **Email (SMTP)**, then the variable's name, **From** and **To**.

A message is refused, sent, or its outcome is not known:

| What happened | The step | Sent again by a retry of the node? |
| --- | --- | --- |
| The server answered 250 after the text | succeeds | — |
| The server refused (sign-in, sender, an address, or the text itself) | fails with the reason | yes, as the same message (same `Message-ID`) |
| The text was written and no answer came (connection lost, no answer in time, the Reddington server stopped) | stops with `it may have been delivered and is not sent again (Message-ID <…>)` | no |
| The step is run again after an attempt that never said how it ended | stops, naming the earlier attempt's `Message-ID` | no |
| The step is run again after the server took the message but the step was not finished | succeeds without sending | no |

The receipt behind this is one row a step in `notify_email_receipts` (`src/notify_receipts.rs`). To settle an uncertain delivery, look for the `Message-ID` in the mail server's log; if the message did not go, replay the run, which sends a new message.

The variable holds the server and the account, and is set where the server runs:

| Value of the variable | What it means |
| --- | --- |
| `smtps://user:password@smtp.example.com` | TLS from the first byte, port 465 |
| `smtp://user:password@smtp.example.com` | STARTTLS on port 587; without it nothing is sent |
| `smtp://user:password@smtp.example.com:2525` | another port |
| `smtp://relay.internal:25?tls=none` | a relay that takes plain connections, no account |

- **Characters in the account.** `@`, `:`, `/` and spaces in the user or the password are written as in any URL: `%40`, `%3A`, `%2F`, `%20`. An address as the user is `mailer%40example.com`.
- **TLS.** The server's certificate must verify. For a mail server behind your own authority, set `SSL_CERT_FILE` (or `SSL_CERT_DIR`) in the environment of the Reddington server. `?tls=none` is the only thing that turns TLS off, and only on `smtp://`.
- **Addresses.** Plain `name@domain`, up to ten, separated by commas or semicolons; the same address twice is sent once. They are read after `{{...}}` were filled in, so a run's input can name a recipient. One address the server refuses and the message goes to nobody.
- **Dry run.** As on the other channels, `dry_run` is on until it is unticked; the step then shows `payload` (`from`, `to`, `subject`, `text`) and sends nothing. **Test / Preview Payload** does the same from the editor, and sends one message when Dry Run is unticked.
- **When it fails.** A message that could not be handed over fails the step, and the notification of that run says why, for example `notify email: the mail server refused the sign-in (SMTP 535)`. What is wrong before anything is sent (the variable is not set, an address is not one) fails the step too; the reason is shown by **Test / Preview Payload** and by the health check (`notify_env_missing`), not on the run.
- **Credential profile.** The node's credential profile is for the HTTP channels; the email channel does not use it.
- **The message.** Plain text in UTF-8, with `Date`, `Message-ID` and `Auto-Submitted: auto-generated`. The step's output has `response_status: 250` when the server took it. That is the server taking it, not the message arriving in a mailbox.

## Phase 157: a schedule that fires once

No schema change and no SQLite change. The line is read in `src/workflow_nodes.rs` (`ScheduleSpec::Once`).

A schedule trigger, and a routine, takes one time instead of a repeating rule:

| Line | When |
| --- | --- |
| `at:2027-01-05T09:00:00Z` | that instant |
| `at:2027-01-05T09:00-03:00` | 09:00 at three hours behind UTC, which is 12:00 UTC |
| `TZ=America/Sao_Paulo at:2027-01-05T09:00` | 09:00 on São Paulo's clock (in the editor: the line `at:2027-01-05T09:00` and the time zone field) |
| `at:2027-01-05 09:00` | 09:00 UTC |

- **Once.** After it fired the trigger stays registered, enabled, with no next run; its line reads `once at 2027-01-05T12:00:00Z · no further run`. Saving the workflow again, or pressing Register / Sync, leaves it fired. Write a new time to use it again.
- **A time that is behind** when the workflow is saved is not an error: the trigger is registered and does nothing. Look at the trigger's line, not at the save, to see whether a time is still ahead.
- **Missed while the server was down**: it fires when the server is back (once), also if the workflow was saved again meanwhile. Paused through its time, it does not fire when resumed.
- **Skipped and repeated hours.** On a zone's clock, `02:30` on the day the clock goes from 02:00 to 03:00 is 03:30 after the change; `01:30` on the day an hour comes twice is the first one.
- **Refused when saved**: a date without a time of day, a time that does not exist (`02-30`, `24:00`), an offset together with a time zone, a zone the system does not know.
- A date and a time are needed; seconds are optional. A number of seconds since 1970 is not read.

## Phase 156: files on a webhook

No schema change and no SQLite change. The body is read in `src/webhook_files.rs`; the option is `files` in `src/webhook_options.rs`.

A webhook reads up to 64 KiB of JSON or text. With **Take files** ticked in the trigger's webhook options it also takes files:

```json
"trigger": {
  "trigger_type": "webhook", "path": "inbox/scans", "method": "POST",
  "secret_env": "SCANS_WEBHOOK_SECRET",
  "options": { "files": true }
}
```

```bash
curl -sS -X POST http://127.0.0.1:3217/api/webhooks/inbox/scans \
  -H "X-Reddington-Secret: $SCANS_WEBHOOK_SECRET" \
  -F title="March invoice" -F scan=@invoice.pdf
```

The workflow's first step is handed:

```json
{
  "title": "March invoice",
  "file_id": "file-…",
  "attachments": [
    { "field": "scan", "file_id": "file-…", "filename": "invoice.pdf", "mime_type": "application/pdf",
      "size_bytes": 48213, "sha256": "…", "kind": "document" }
  ],
  "webhook": { "path": "inbox/scans", "method": "POST", "headers": {}, "query": {}, "body": { "…": "the same" } }
}
```

| What arrives | How it is read |
| --- | --- |
| `multipart/form-data` | text fields are the body's fields (a field sent twice is a list); file parts are files |
| a body of another type that is not JSON, text, XML or a form (`application/pdf`, `image/png`, `application/octet-stream`) | one file, field `data`, named by `Content-Disposition: attachment; filename="…"` or `upload` |
| JSON, text, XML, a urlencoded form, an empty body | as on any webhook |

- **Where the files go.** Into the File Vault of the workflow's workspace, like an upload. A `media` node reads `attachments`; an HTTP node sends one on with `{"name": "file", "file_id": "{{input.file_id}}"}` (Phase 154).
- **Who may send them.** The trigger needs `secret_env` or `allowed_ips`; saving it without either is refused. A caller without the secret is answered `401` without their body being read.
- **Limits.** 4 files a call, 10 MiB a file, 12 MiB a call, 32 parts, 16 KiB of text in a form (the run's input is a payload of 64 KiB and holds the body three times: at the top, under `input` and under `webhook`). Past them the call is answered `400 invalid_form` with the reason, or `413` for the body as a whole.
- **`file_id` and `attachments` are the server's.** A form field of either name is dropped, so the ids a workflow reads there are always of files this call brought.
- **No run, no file.** If the call is refused after its files were stored (the wrong method, a test call nobody listens for, a full queue, a full vault part of the way), they are deleted again. Each file is held by a receipt from the moment it is stored until its run is queued; what a server that stopped, or a caller that hung up, leaves behind is deleted ten minutes later, at start or by the janitor.
- **In JSON too.** A JSON body sent to a webhook that takes files has `file_id` and `attachments` taken out as well.
- **`409 changed`.** If the webhook was edited, moved to another workspace or replaced while the body was on its way, the call is answered `409` with `"error": "changed"` and nothing of it is stored. Call again. (Every webhook does this, with files or not.)
- **`429 busy`.** `REDDINGTON_WEBHOOK_FILES_AT_ONCE` calls with files (default 4) are read at once; one more is answered `429` with `Retry-After: 1`.
- **Its own workspace or none.** A workflow whose workspace cannot be read stores nothing; the `default` workspace does not stand in.
- **Files stay** in the vault after the run, as with a kept response (Phase 155): delete them there. A full vault (256 files) answers `400` with `files: workspace file vault is full`.
- `raw_body` and `files` cannot both be set: a body handed on as text is not split into files.

## Phase 155: a response kept as a file

No schema change and no SQLite change. The rule is in `src/workflow_http.rs` (`keep_response_file`); the body is written by `integrations/http_request.py`.

An HTTP step reads up to 32 KiB of a response into its output. That is right for an API's JSON and wrong for a download. In the **Response file** block of the node's parameters, tick **Keep the response as a file in the File Vault**:

```json
"http": {
  "method": "GET", "url": "https://api.example.com/reports/{{input.id}}/pdf",
  "credential_profile_id": "example-api",
  "response_file": { "filename": "report-{{input.id}}.pdf" }
}
```

The step's output is then:

```json
{
  "status": 200, "ok": true, "body_json_or_text": null,
  "file_id": "file-…",
  "file": { "file_id": "file-…", "filename": "report-42.pdf", "mime_type": "application/pdf",
            "size_bytes": 48213, "sha256": "…", "kind": "document" }
}
```

- **Where it goes.** Into the File Vault of the workflow's workspace, like an upload: it is listed in the vault, read by a `media` node, and can be sent on by another HTTP node as a multipart part (`"file_id": "{{input.file_id}}"`).
- **Its name.** `filename` if the node gives one (a template); else the name in the response's `Content-Disposition`; else the end of the address; else `response`. Only a file name is taken: `../../x` from the other side becomes `x`, and from the node's own template fails the step (`response_file: "…" is not a file name`).
- **Its type.** The response's `Content-Type`, when it is one; else from the name's extension.
- **A name that is no file name** (`../../x` once its template is filled in) fails the step before the request is sent.
- **Stored with its step.** The file is stored and the step finished in one database call. If the run was cancelled or the step lost its lease while the request was out, nothing is stored; if the workflow is in another workspace by then, the step fails with `response_file: the workflow changed workspace while the request was out`; if the step cannot be finished, the file is deleted again.
- **What is kept.** A success (2xx) only. Another status is an ordinary answer: `ok: false`, the body in the output, no file.
- **Limits.** 10 MiB (`response_file: the response is larger than the 10 MiB a File Vault file may be`), not empty, and room in the vault (256 files per workspace). The download has the node's `timeout_ms`, 30 s at most.
- **Each run adds a file.** Files are not removed with the run: delete them in the File Vault, or the vault fills and the step fails with `response_file: workspace file vault is full`.
- A paged request cannot be kept as a file.

## Phase 154: form bodies in the HTTP node

No schema change and no SQLite change. The rule is in `src/workflow_http.rs`; the body is built by `integrations/http_request.py`.

An HTTP node has one body. Besides JSON and text there are now two forms, in the **Form body** block of the node's parameters:

```json
"http": {
  "method": "POST", "url": "https://auth.example.com/token",
  "body_form": { "grant_type": "client_credentials", "scope": "{{input.scope}}" }
}
```

```json
"http": {
  "method": "POST", "url": "https://api.example.com/v1/files",
  "credential_profile_id": "example-api",
  "body_multipart": [
    { "name": "purpose", "value": "{{input.purpose}}" },
    { "name": "file", "file_id": "{{input.file_id}}" },
    { "name": "cover", "file_id": "file-1798413104225-1", "filename": "cover.png", "content_type": "image/png" }
  ]
}
```

| Field | Sent as | Limits |
| --- | --- | --- |
| `body_form` | `application/x-www-form-urlencoded`; every value encoded after its template is filled in | 32 fields, 32 KiB |
| `body_multipart` | `multipart/form-data`; a part is a text (`value`) or a File Vault file (`file_id`) | 16 parts, 4 files, 32 KiB of text, 10 MiB of files together |

- **Where a file id comes from.** The File Vault shows it (**Copy file_id**); the attachments of a run carry it (`attachments[].file_id` in the input); a `media` step hands `file_id` on. The id is a template, so `{{input.file_id}}` works.
- **Its own workspace only.** The file is looked for in the workspace of the workflow. Another workspace's file, a removed file or a text that is no id fails the step before a request is made: `invalid_output: body_multipart: part "file" names no file of this workspace's File Vault`.
- **Name and type.** A file is sent under its stored name and type; `filename` and `content_type` replace them for that part. Names with quotes, slashes or line breaks are refused when the workflow is saved.
- **One body.** `body_json`, `body_text`, `body_form`, `body_multipart`: two of them are refused when saved; the editor names the fields that are filled in. A form writes its own `Content-Type`; remove a header of that name.
- **Credentials** work as with any body (`credential_profile_id` or `auth_env_var`). A text that turns out to hold a credential when its template is filled in is not sent.
- **The output** is that of any HTTP step. Nothing of a file is written to the run, and a plan names the parts only.
- **Import cURL** keeps the text parts of `-F`; a `-F file=@…` is named as left out, because the file is on the computer the command ran on.
- A multipart body cannot be paged (Phase 104), and the node's `timeout_ms` (30 s at most) is the time the upload has.

## Phase 153: listening for a test call on a webhook

A webhook trigger has two addresses: the live one, `/api/webhooks/{path}`, and a test one, `/api/webhook-tests/{path}`. The test one is closed until you ask for a call.

In the Studio: open the trigger, **Listen for a test call**. The test URL appears with a countdown of two minutes. Point the other service at it (or `curl` it) once:

```bash
curl -sS -X POST http://127.0.0.1:3217/api/webhook-tests/orders/new \
  -H 'Content-Type: application/json' -d '{"order": 7}'
```

The editor then shows what arrived (method, headers, query, body), the run it started, and the status the caller was answered with. The body is copied to **Test payload JSON**, so **Test Fire** repeats it while you change the workflow.

| | Live URL | Test URL |
| --- | --- | --- |
| Answers | whenever the trigger is active | only while an editor listens, one call |
| Paused trigger | `409` | taken, while listening |
| Method, secret or sign-in, allowed addresses and origins, body limit | checked | checked the same way, before the call is taken |
| Not listening | — | `404` `not_listening` |
| Runs the workflow | yes | yes: a real run, marked `test call · ` in the trigger's history |

By API, for a script that drives the editor's side:

```bash
curl -sS -X POST   http://127.0.0.1:3217/api/triggers/$TRIGGER_ID/listen -d '{}'   # start; answers the test path and when it ends
curl -sS           http://127.0.0.1:3217/api/triggers/$TRIGGER_ID/listen           # idle | listening | received | expired
curl -sS -X DELETE http://127.0.0.1:3217/api/triggers/$TRIGGER_ID/listen           # stop
```

Limits to know: what is listened for lives in the memory of the server that was asked (a restart forgets it; several servers do not share it); the run is real, so a workflow that sends mail or writes a table does so on a test call; what is shown leaves out the headers that carry a credential, as the workflow never gets them; 32 triggers listen at once, and what arrived stays readable for ten minutes.

## Phase 152: an OpenAPI document of the API

`GET /api/openapi.json` describes the routes a script or another service calls, as an OpenAPI 3.1 document. It is the file `src/openapi.json` of the repository, built into the binary, so a server describes the version it is.

```bash
curl -sS http://127.0.0.1:3217/api/openapi.json -o reddington-openapi.json
# with sign-in on: -H "Authorization: Bearer $REDDINGTON_API_KEY"
```

In the Studio: **Publish** dialog, **Download OpenAPI**.

What it covers:

| Group | Operations |
| --- | --- |
| Access | `POST /api/session`, `GET /api/access` |
| Workflows | `GET`/`POST /api/workflows`, `GET /api/workflows/{id}` |
| Runs | `POST /api/runs`, `GET /api/runs/{id}`, `GET /api/workflows/{id}/runs`, `GET /api/runs/{id}/events`, `POST /api/runs/{id}/cancel`, `POST /api/runs/{id}/replay` |
| Publications | `GET /api/published`, `GET`/`POST`/`DELETE /api/workflows/{id}/publish` |
| Published workflows | `POST /api/run/{slug}`, `GET /v1/models`, `POST /v1/chat/completions`, `POST /v1/responses`, `POST /mcp`, `POST /mcp/{slug}` |
| System | `GET /api/system/health`, `GET /api/system/metrics`, `GET /api/openapi.json` |

Two keys are named in it. `studio` is a session token or an API key (Phase 107), needed only with sign-in on. `publication` is the key of one publication, when it has one.

How it is kept true: `tests/studio_phase152_openapi_smoke.py` calls every operation on a running server. An answer whose status the document does not list for that operation, or whose body does not fit the schema given for that status, fails the test; so does a status the document lists that the test never sees, unless the test names it with the reason. A route changed without the document, or the document without the route, fails CI.

What it is not: a list of every route. The Studio uses many more (the editor, chat, arena, integrations, tables, files, triggers); those are not described and may change with the editor. A workflow document is described by its outer shape only (`id`, `name`, `nodes`, `edges`): what each of the node kinds carries is in the node editor and in **Export JSON**, not in this file. The bodies of the server-sent streams are given as text.

## Phase 151: `POST /v1/responses` for published workflows

A published workflow already answers `POST /v1/chat/completions`. Newer OpenAI clients and agent frameworks speak the Responses API instead; this is the same run asked for and answered in that shape. Nothing is switched on: a publication answers both, under the same key (`auth_env_var`).

```bash
curl -sS http://127.0.0.1:3217/v1/responses \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer $SUPPORT_DESK_KEY" \
  -d '{"model":"reddington/support-desk","instructions":"Answer in one paragraph.","input":"Where is my order?"}'
```

What is read from the request:

| Field | Meaning |
| --- | --- |
| `model` | `reddington/{slug}` or the bare slug of the publication |
| `input` | a text (one user message), or a list of messages: `{"role": "user" \| "assistant" \| "system" \| "developer", "content": …}`, where content is a text or a list of text parts (`input_text`, `output_text`, `text`). Up to 200 items |
| `instructions` | sent first, as a `system` message |
| `stream` | `true` for server-sent events |

The workflow receives what it receives from a chat completion: `prompt` and `input` (the last user text), `messages` (roles and texts in order) and `conversation`.

Refused with `400` before any run starts, because ignoring it would change what the caller gets:

- `tools` that is not empty: a published workflow uses the tools it was built with.
- `previous_response_id`, `conversation`: responses are not stored; send the earlier messages in `input`.
- `prompt` (a stored template), `background: true`.
- An input item that is not a message (`function_call_output`, `reasoning`, `item_reference`…), a content part that is not text (`input_image`, `input_file`, `input_audio`), a list without a user message that has text.

Everything else in the request (`temperature`, `max_output_tokens`, `metadata`, `store`, `text`, `reasoning`, `truncation`, `user`…) is read past: the workflow's own nodes decide the model and its settings.

The answer:

```json
{
  "id": "resp_reddington_41", "object": "response", "status": "completed",
  "model": "reddington/support-desk", "created_at": 1798400000,
  "output": [{"id": "msg_reddington_41", "type": "message", "role": "assistant", "status": "completed",
              "content": [{"type": "output_text", "text": "…", "annotations": []}]}],
  "usage": {"input_tokens": 12, "output_tokens": 30, "total_tokens": 42,
            "input_tokens_details": {"cached_tokens": 0}, "output_tokens_details": {"reasoning_tokens": 0}},
  "tools": [], "tool_choice": "none", "store": false, "reddington_run_id": 41
}
```

- `usage` is what the run's model calls came to (all nodes, sub-workflows included), as on the chat route. Cached and reasoning tokens are not counted apart, so both read `0`.
- A run that did not succeed is not answered with a response object: `502` (`run_failed`) or `504` (`run_unfinished`, after 20 seconds), with the error body of the chat route.
- With `stream: true` the events are, in order: `response.created`, `response.in_progress`, `response.output_item.added`, `response.content_part.added`, one `response.output_text.delta` per piece of text, then `response.output_text.done`, `response.content_part.done`, `response.output_item.done` and `response.completed`, which carries the whole response. Each is numbered (`sequence_number`) and named in its `event:` line. There is no `[DONE]` line.
- Text arrives while the model writes when the workflow ends in one model node, and in one piece at the end otherwise, exactly as in Phase 102. If the run fails, or stores an answer that does not begin with what was sent, the stream ends with `response.failed` (the reason in `response.error.message`) and never with `response.completed`.

One change reaches the chat route too. The `502`/`504` answers now carry `x-should-retry: false`. The official OpenAI SDKs retry a 5xx twice by default, and here each retry was a new run of the workflow, with whatever it does done again: one failed call measured as three runs. The header is the one those SDKs read to stop.

Checked by hand, outside CI, with the official OpenAI Python SDK (3.76.1) as the client: `responses.create` with and without `stream`, the `responses.stream` helper and its final response, the refusal of `tools`, and that the chat routes still answer.

## Phase 150: published workflows as MCP tools

The Studio already calls MCP servers (the `mcp_tool` node, agent tools, the connector registry). This is the other direction: an agent elsewhere (a coding assistant, a chat client, another orchestrator) calls a workflow built here as one of its tools. n8n has this as the MCP Server Trigger and the instance-level MCP server; Hermes exposes its agent the same way.

There is nothing to switch on beyond publishing. **Publish** (`•••` > Publish) is the act that makes a workflow callable from outside the editor, and the same publication now answers in a fourth way:

| Endpoint | Serves | Who may call |
| --- | --- | --- |
| `POST /mcp` | every published workflow of the default workspace; `?workspace_id=<id>` for another | the Studio's own users. Without sign-in: whoever reaches the local server. With sign-in: an **editor** or the owner, by session or by API key (`reddington api-key <name> editor --write`). A viewer is refused. |
| `POST /mcp/{slug}` | that one published workflow | whoever holds the key of the publication (`Authorization: Bearer <value of its auth_env_var>`), with no sign-in, as for `/api/run/{slug}`. A publication without a key answers anyone who reaches the server. |

A tool is:

- **name**: the slug; **title**: the publication's title; **description**: its description, or `Runs the published workflow "<title>".`
- **inputSchema**: from the publication's input fields. `{"fields": [{"name", "label", "type", "required"}]}` or a bare list becomes a JSON Schema object (types `string`, `number`, `boolean`; a field is required unless it says otherwise or is a checkbox); a JSON Schema with `properties` is passed on; with neither, one required string `prompt`.

A call (`tools/call`) starts a run of the workflow with the arguments as its input, waits for it, and answers:

| The run | The answer |
| --- | --- |
| succeeded | its output as text; when the output is an object, also as `structuredContent` |
| ended another way | `isError: true`, `Run N ended in <state>.` |
| still going after 50 seconds | not an error: `Run N was still running after 50 seconds and goes on. Do not call again: read its result with the run_result tool and run_ref "mcp-…".`, with `structuredContent: {run_id, run_ref, state, finished: false}` |
| waits for a person (`human_input`) | the same at once, without sitting out the wait |
| could not start (the publication is held to tests no revision passed; the queue is full) | `isError: true`, with the reason |

An unfinished run is not reported as a failure on purpose: a model that reads a failure tends to call again, and each call is a new run.

`run_result` (`{"run_ref": "mcp-…"}`) is on every endpoint. It reads the run as the call would have, by the reference the unfinished call gave and by nothing else. The reference is 128 random bits made for that call; a run's number is not accepted, because numbers count up and a publication without a key answers every caller: one caller could otherwise read what another's run carried. A reference that no tool call was given, the reference of a run of another publication (on `/mcp/{slug}`) or of another workspace, and a run started in the Studio all read the same: `No run of a tool of this server has this run_ref.` A run past its keep time (Phases 100, 105, 108) says so. A call that finished gives no reference: its answer is the result.

Nothing new is stored for this: the reference is the run's idempotency key, the place a run already keeps its caller's own name for it.

The transport is Streamable HTTP answered with plain JSON:

- One JSON-RPC message per POST. A request gets `200` and one JSON answer; a notification gets `202` and no body. A batch is refused (`400`, `-32600`).
- Methods: `initialize`, `ping`, `tools/list`, `tools/call`. Anything else: `-32601`. An unknown tool or bad arguments: `-32602`.
- Protocol versions 2025-11-25, 2025-06-18, 2025-03-26. `initialize` answers the client's version if it is one of these and the newest otherwise. A request with another `MCP-Protocol-Version` header gets `400`.
- `GET` and `DELETE` answer `405`: no server-sent stream, no session, no `MCP-Session-Id`.
- The body is at most 64 KiB. A request from a page of another origin is refused (`403`) by the guard every route is behind.

An entry for a client that takes a URL and headers (the publish dialog writes it for the open workflow, with the key named by its variable and never written out):

```json
{
  "mcpServers": {
    "order-lookup": {
      "type": "http",
      "url": "http://127.0.0.1:3217/mcp/order-lookup",
      "headers": { "Authorization": "Bearer ${ORDER_LOOKUP_KEY}" }
    }
  }
}
```

For every published workflow at once, the URL is `http://127.0.0.1:3217/mcp` and, with sign-in on, the header carries an editor's API key.

Checked with the official MCP Python SDK (`mcp` 2.4.1) as the client, by hand, outside CI: it settled on 2025-11-25, listed the tools and called them on both endpoints. Not checked with any other client.

## Phase 108: a workflow's own keep time for run data

The instance can bound how long any run keeps what it carried, by age (Phase 100) and by count (Phase 105). Some workflows need less than the instance gives: one that handles personal data on its happy path and should hold it for minutes, or one whose successful runs are of no interest while its failures are worth a week.

| Field of the workflow | In the editor (`•••` menu) | Applies to |
| --- | --- | --- |
| `run_keep.success_minutes` | Keep run data after success (min) | runs that ended `succeeded` |
| `run_keep.failure_minutes` | Keep run data after failure (min) | runs that ended any other way: failed (dead-letter), cancelled, stopped at a ceiling |

Each is optional, from 1 to 5,256,000 minutes (ten years). An empty field leaves those runs to the instance.

- **What a run loses** is what a run past the instance's keep time loses, by the same code (`src/run_expiry.rs`): its input, the output and failure of every step, and the copies other tables hold. The run stays listed with its state, times, token counts and cost; it carries a `run.expired` event; a replay of it is refused with the reason.
- **Whichever comes first.** With `REDDINGTON_RETAIN_RUN_DAYS` or `REDDINGTON_RETAIN_RUN_COUNT` set as well, a run loses its content at the first bound it passes. A workflow cannot ask for more than the instance gives.
- **Judged by its revision.** A run is held to the setting of the revision it ran with. Saving a setting never removes the content of runs that ended before it was saved; removing a setting does not spare the runs that ran with it.
- **When.** On the janitor's timer (`REDDINGTON_JANITOR_SECS`, 30 seconds by default), also while the server is idle: a run goes between its minute and one janitor interval after it.
- **Left alone**, as by the instance's keep time: a run that has not ended, a sub-workflow's run while its parent has not ended, a failed run that is not in the dead-letter queue yet. The dead-letter queue keeps its own copy of the input, so a failed run can still be replayed from the queue after its `failure_minutes`.
- **Recorded.** A pass that removes anything writes one audit entry per workspace, in the transaction that removes; `runs_by_workflow_setting` says how many of its runs went by a workflow's setting. If the entry cannot be written, no run changes.
- **Nothing stored.** The settings are read from the revisions and the progress of the passes is in memory, as for the instance's keep time. A pass first looks (plain reads) and only takes the write lock when a run is due.

Measured (the look's query run on its own in this container, against a database of 400,000 runs, 200,000 of them of the one workflow with a setting): about 45 ms per pass, and about 165 ms for the look at every run of that workflow that happens once in 120 passes. It grows with the runs of the workflows that have a setting, not with the runs of the instance.

Compared with n8n: n8n has "Save successful / failed production executions" per workflow, and an execution that is not saved is not listed at all. Here the run is always listed and what it carried goes after the minutes asked for, one at the least. The n8n import converts "do not save" to one minute and says so in its report.

## Phase 107: API keys for programs

A person signs in and gets a session of 30 minutes. A program that calls the API every few seconds, or once a night, should not hold a person's token or sign in again each time. With sign-in configured, an owner can give it a key of its own.

| Step | How |
| --- | --- |
| Make a key | On the server's machine: `reddington api-key <name> <editor\|viewer> [--days N] --write`. It appends the key to the sign-in file (`REDDINGTON_AUTH_FILE`, which must already have its owner) and prints the key once. |
| Take it in | Audit > Members > **Reload members**, or restart the server. |
| Use it | `Authorization: Bearer <key>` on each request. No call to `/api/session`. |
| See the keys | Audit > Members lists them with the people: `name · API key · until <date>`, or `no end date`, or `expired <date>`. |
| Change or end one | In the same list: set the role to editor or viewer, or **Remove**. `PATCH` and `DELETE /api/access/members/{name}` do the same. |

A Prometheus job for the metrics page of Phase 106, with a read-only key kept in a file only the scraper can read:

```yaml
scrape_configs:
  - job_name: reddington
    metrics_path: /api/system/metrics
    authorization:
      credentials_file: /etc/prometheus/reddington.key
    static_configs:
      - targets: ["127.0.0.1:3217"]
```

- **What is stored.** The sign-in file gains one entry per key: its name, its role, the SHA-256 of the key, and `api_key` with when it was made and when it ends. The key is 256 random bits, shown in the terminal where it was made and nowhere else. Nothing about keys is in SQLite; no API call creates or returns one.
- **Roles.** `viewer` reads what a viewer reads; `editor` also saves workflows, starts runs and uses the chat. A key is never an owner and never an agent profile: it cannot read the audit log, manage members, change credentials or providers, publish a workflow or approve an agent's request.
- **End.** `--days N` (1 to 3650). Past its end the key is refused with 401, and a session it had open ends at that moment, not at its next renewal. The entry stays in the list, marked expired, until an owner removes it.
- **Removal and change.** A key removed or given another role stops, or changes, before the request that did it returns; run, chat and Arena streams it had open end as they do for a person (Phase 50).
- **In the audit log** the actor of what a key does is the key's name. Making a key is done in a terminal and is not an audit entry; taking it in is (`member:all`, with the names added).
- **Not a second way to sign in.** `POST /api/session` refuses a key's name with the answer it gives a wrong token. A person's sign-in token sent as a bearer token is refused: only a session token or a key is accepted there.
- **Limits of the file apply.** People and keys together: 32 entries, 16 KiB.
- An older server refuses a sign-in file that has a key in it (it does not know the field) and does not start. A file with no key reads the same before and after.

Compared with n8n: n8n makes API keys in its settings page, with scopes per resource on the enterprise plan and an optional expiry. Here a key is made in a terminal on the server, so that no key travels over HTTP, and its scope is one of two roles.

## Phase 106: metrics for a monitoring system

No schema change and no SQLite change. The page is written by `src/metrics.rs`.

`GET /api/system/metrics` answers with what System Health shows, as numbers in the Prometheus text format (`text/plain; version=0.0.4`). System Health has a link to it.

```yaml
# prometheus.yml
scrape_configs:
  - job_name: reddington
    metrics_path: /api/system/metrics
    static_configs:
      - targets: ["127.0.0.1:3217"]
```

| Family | Type | What it counts |
| --- | --- | --- |
| `reddington_info{version,workflow_schema}` | gauge | always 1 |
| `reddington_process_start_time_seconds`, `reddington_process_resident_memory_bytes` | gauge | this process (memory on Linux only) |
| `reddington_runs{state}` | gauge | runs in the database by state; a state with no run has no line |
| `reddington_queue_steps{state}` | gauge | steps `ready`, `running`, `waiting` |
| `reddington_queue_open_runs`, `reddington_queue_workers{state}`, `reddington_queue_peak_concurrency` | gauge | runs not ended; workers `configured`, `alive`, `busy` |
| `reddington_queue_claims_total`, `reddington_queue_lease_recoveries_total` | counter | since the database was created |
| `reddington_dead_letter_entries{status}` | gauge | `open`, `replayed`, `dismissed`, each from zero |
| `reddington_run_model_calls_total`, `reddington_run_model_tokens_total{direction}`, `reddington_run_model_cost_usd_total` | counter | model use of workflow runs, from the ledger the run ceilings read |
| `reddington_guard_events_total{event}` | counter | the counters of `protection.counters`, for this process since it started |
| `reddington_stream_relay_rows`, `reddington_stream_relay_bytes`, `reddington_streams{what}` | gauge | live model text waiting in the database and held in memory |
| `reddington_database_bytes` | gauge | the database file and its write-ahead log |

- **Access** is that of System Health. With no sign-in configured, the page answers as the rest of the API does. With sign-in, it needs a session of any role (`Authorization: Bearer <session token>` from `POST /api/session`, 30 minutes) or, for a scraper, a viewer API key (Phase 107).
- **No names chosen by users.** The labels are `state`, `status`, `direction`, `event`, `what`, `version` and `workflow_schema`, with values from the code and the run states. There is no label per workflow, workspace or provider, so the number of series stays the same however much the instance is used.
- **No content.** No input, output, prompt, address, credential or name of an environment variable is on the page.
- Counters that come from the database (`reddington_queue_*_total`, `reddington_run_model_*_total`) survive a restart; `reddington_guard_events_total` starts from zero with the process, which Prometheus reads as a counter reset.
- With workers in processes of their own, the page is served by the server process: the database numbers cover the whole instance, the process numbers and guard counters are the server's.

Compared with n8n: n8n serves `/metrics` without sign-in when `N8N_METRICS=true`, with optional labels per workflow and node type. Here the page is always there, under the sign-in of the instance, and has no label per workflow.

## Phase 105: a keep count for run data

No schema change and no SQLite change. The rule is in `src/run_expiry.rs`, beside the keep time in days.

Phase 100 gave run data an age: `REDDINGTON_RETAIN_RUN_DAYS`. A busy instance fills its disk by number of runs, not by age, so there is now a second bound:

```
REDDINGTON_RETAIN_RUN_COUNT=10000
```

- The runs that ended last, that many, keep their input and outputs. Each older run is treated exactly as a run past its days: it stays listed with its state, times, steps, token counts and cost, carries a `run.expired` event, loses what it carried, and a replay of it is refused with 409.
- **What counts**: every run that ended, whatever its state, and whether or not it still has its content. A sub-workflow's run is a run. A run that has not ended (queued, running, waiting on a form) is not counted and is never taken.
- **Both bounds**: with days and a count set, a run loses its content at whichever comes first.
- Runs that ended in the same millisecond as the oldest kept run are kept with it, so the janitor never takes one of the newest.
- What Phase 100 leaves alone is left alone here too: a child run whose parent has not ended, a dead-letter run not yet in the queue, dead-letter entries, checkpoints.
- The janitor applies it on its timer, with the server idle, in batches, in the same transaction as its audit entry (`removed`, and `policy` with `run_count`).
- 1 to 10,000,000; any other value stops the server at start. Off by default: nothing changes for an instance that does not set it.
- System Health shows it in "History retention": `run data 30 d, newest 10000`.

Compared with n8n: `EXECUTIONS_DATA_PRUNE_MAX_COUNT` deletes the executions over the count. Here the run stays in the list and in the budgets, and loses its data.

## Phase 104: pagination in the HTTP node

No schema change and no SQLite change. The rule is in `src/http_pagination.rs`.

Most APIs hand a list out in pages. Until now one HTTP step read one page. The node's parameters have a **Pagination** block, closed until used:

```json
"http": {
  "method": "GET", "url": "https://api.example.com/items?per_page=100",
  "credential_profile_id": "example-api",
  "pagination": { "mode": "page_number", "param": "page", "items_path": "data", "max_pages": 20 }
}
```

| `mode` | How the next page is asked for | Needs |
| --- | --- | --- |
| `page_number` | `param` counts pages: `start` (default 1), then `+ step` (default 1) | `param` |
| `offset` | `param` counts items: `start` (default 0), then `+ step`, the page size | `param`, `step` |
| `cursor` | the value at `next_path` of the response goes into `param` | `param`, `next_path` |
| `next_url` | the address at `next_path` of the response | `next_path` |
| `link_header` | the response's `Link` header, `rel="next"` | |

- `items_path` says where the list is in each response (`data`, `result.rows`). Without it the response itself must be a list.
- `max_pages` is 1 to 50 (default 10). `interval_ms` (up to 5000) is a pause between two requests, for APIs with a rate limit.
- **The output** is that of an HTTP step with `items` in place of `body_json_or_text`: the items of all pages in order, `pages` (requests made), `page_stop` and `more`. `status`, `ok` and `headers_subset` are those of the last response.
- **Where the pages stop** (`page_stop`): `end`, the API had no more (an empty page, or no next page named); `max_pages`; `size`, the items no longer fit a step's output of 64 KiB together with what the run already carries; `status`, a page answered outside 2xx, in which case `ok` is false and `body_json_or_text` holds that page's body. `more` is true for `max_pages` and `size`.
- **One host.** Every page is asked for with the node's credential, so a next address must have the scheme, host and port of the first. Another host fails the step (`invalid_output: page N: the next page is on another host…`) and nothing is sent there. An address may be whole, from the root (`/items?page=2`), a query alone (`?page=2`) or beside the current one.
- **Circles.** A next address that was already read, or a page with the same items as the page before (an API that does not read the page setting), fails the step instead of running to the ceiling.
- **Mistakes are named.** A response with no list at `items_path` on the first page, a list that is not one, a response that is not JSON: the step fails with the page number and the reason. After the first page, a missing list ends the pages.
- Only GET and POST can be paged. Each page has the node's `timeout_ms`; a run's time ceiling (Phase 103) or a cancel stops the step between or during requests. A failure that passes (the network) fails the step, and its retry starts again at the first page.
- A node without `pagination` sends one request and answers as before. One addition for every HTTP step: the `Link` response header is now in `headers_subset`.
- The n8n converter does not carry a node's pagination over; its report says so.

Compared with n8n: n8n's HTTP Request has "update a parameter in each request" and "response contains next URL", with expressions for the parameter and for when to stop. Here the five common shapes are settings without expressions, the stop rules are fixed, the cursor goes in the query only, and the result is one list in one step's output, bounded by its 64 KiB.

## Phase 103: a time ceiling for a run

No schema change and no SQLite change. The rule is in `src/run_limits.rs`; `limits` gains `max_seconds`.

Next to the three ceilings of Phase 52, the editor has **Max seconds / run**: how long one run of the workflow may take, from when it is asked for until it ends.

```json
"limits": { "max_seconds": 900 }
```

- **What counts.** Wall-clock time since the run was admitted: time in a wait node, waiting for a person's answer or approval, a retry's pause and time in a busy queue all count. 1 to 604,800 seconds (seven days). Empty: no ceiling.
- **What happens at the ceiling.** The run is stopped wherever it stands. A step being worked on is settled with `run_limit_time` and its call (a model, an HTTP request, a tool) is dropped; the rest of the run is cancelled, with its waits, human tasks, approval gates and sub-workflow runs. The run is dead-lettered like any failed run: it is in the dead-letter queue, its error workflow runs, and the run pill shows "stopped at time ceiling".
- **How exact.** The check runs once a second, and a worker notices a stopped run within a third of a second: a run ends up to about a second and a half after its ceiling.
- **For every run.** `REDDINGTON_RUN_MAX_SECONDS` sets the ceiling for all workflows; the lower of the two applies. `GET /api/runs/{id}/limits` and `protection.run_limits` in `/api/system/health` show it.
- **Headless and separate workers.** `reddington run` and `reddington worker` check it too. `--timeout` of `reddington run` is unchanged: it cancels the run (exit code 2); the ceiling fails it (exit code 1).
- **From n8n.** The converter carries a workflow's `settings.executionTimeout` over as `limits.max_seconds` (above seven days it is lowered and listed as pending).
- A replay is a new run with its own clock.
- **Spend of a dropped call.** A model call in progress when its run is stopped, or cancelled, is counted in the run's spend: the prompt that was sent and, for an `llm` node, the text received by then. For the other nodes that call models (`agent`, `crew`, `router`, `compare`, `loop`) the dropped call counts with its prompt only. Before this phase such a call was not counted at all.

Compared with n8n: n8n's "Timeout Workflow" setting stops an execution after a time. Here time spent waiting counts as well, and an instance-wide ceiling cannot be raised by a workflow.

## Phase 52 run ceilings and the release gate

SQLite `user_version` becomes 61 (a table for what each step spent on model calls, and two columns for the release gate); workflows stay on `schema-26`. Details and tests: section 9 of `docs/OPERATIONAL_PROTECTION.md`.

**Run ceilings.** In the editor, next to "Error Fallback Workflow", three fields set what one run of the workflow may spend: **Max tokens / run**, **Max cost / run (USD)** and **Max steps / run**. Empty means no ceiling. They are saved in the workflow as `limits`:

```json
"limits": { "max_tokens": 200000, "max_cost_usd": 2.5, "max_steps": 200 }
```

- Tokens and cost count every model call the run makes, in any node (`llm`, `agent` and its tool loop, `crew`, `router`, `compare`, `loop`) and in its sub-workflows. Tokens are estimated at four characters each over the prompt sent and the text received, as in the cost tracker; cost uses the provider's rates and is zero for local providers.
- A call whose prompt would pass the token ceiling is not sent. Neither is a call made after the cost ceiling was reached. The run then stops: the step fails with `run_limit_tokens`, `run_limit_cost` or `run_limit_steps`, is not retried, and takes no on-error branch. The run pill shows "stopped at token ceiling" with what was spent.
- Reaching the token or cost ceiling does not fail steps that call no model: they still run.
- An operator can set ceilings for every run with `REDDINGTON_RUN_MAX_TOKENS`, `REDDINGTON_RUN_MAX_COST_CENTS` and `REDDINGTON_RUN_MAX_STEPS`. For each ceiling the lower of the workflow's and the instance's value applies. A value that is not a valid ceiling stops the server from starting.
- `GET /api/runs/{id}/limits` returns the ceilings in force, the workflow's and the instance's own, the spend (`tokens`, `cost_usd`, `model_calls`, `steps`) and `stopped_by`. `GET /api/system/health` shows the instance ceilings in `protection.run_limits`.

**Release gate.** In the publish dialog, **Serve only a revision that passed its tests** holds the published API (`/api/run/{slug}`), the app page and the OpenAI-compatible endpoint to the workflow's test suite:

- Calls run the newest revision whose whole suite passed. Saving a new revision does not change what callers get until the tests are run on it and pass.
- A test run counts when it ran every test the workflow has now, after each of them was last edited, and failed none. Running only some tests, or editing a test afterwards, does not count.
- With no revision that passed, publishing with the gate on is refused (409), and so are calls to an app already published.
- The dialog shows which revision is served and why a newer one is held back; `GET /api/workflows/{id}/release-gate` returns the same.
- Test runs of a workflow held to its tests are kept whatever `REDDINGTON_RETAIN_TRACE_DAYS` says.

**Revisions.** Saving or executing a workflow that was not edited no longer creates a new revision (it did, since the error fallback selector was added). Without this, every run from the editor would have left a gated workflow one untested revision ahead of what callers get. To save a revision of an unchanged workflow on purpose, type a version note.

## Phase 53 agent sandboxes per run

SQLite `user_version` becomes 62 (one table, `agent_sandboxes`); workflows stay on `schema-26`. Details, threat model and tests: section 10 of `docs/OPERATIONAL_PROTECTION.md`.

Until now every agent's `fs_list`, `fs_read`, `fs_write` and `shell_run` worked in one folder, `REDDINGTON_AGENT_WORKSPACE`, and `shell_run` ran as the server's own user. That is still the default. An agent can now work in a sandbox that belongs to its run:

- **Per node.** In the agent's editor, **Tool workspace** offers *Instance default*, *Shared folder* and *Sandbox of this run*. It is stored as `"sandbox": "run"` in the node's `agent` object. The line under the field says what a sandbox means on this server.
- **For the whole instance.** `REDDINGTON_SANDBOX_SCOPE=run` puts every agent in a sandbox of its run; a node cannot opt out.

All agent steps of one run share one sandbox, `REDDINGTON_AGENT_WORKSPACE/.sessions/run-<run id>`. Another run, a sub-workflow's run included, has another. How far a sandbox is kept apart depends on what the server process can do, found by trying it at start:

| Isolation | When | What a command in the sandbox cannot do |
| --- | --- | --- |
| `none` | the server does not run as root | Nothing beyond its own folder being the working directory: it runs as the server's user. |
| `user` | the server runs as root and `setpriv` is installed | Read the database, the file vault, the server's environment or another sandbox; signal the server; gain privileges (`no_new_privs`, no capabilities); leave a process running after the call. |
| `namespaces` | `user`, and the server may create namespaces (`unshare`) | The above, and: see other processes, share `/tmp`, `/var/tmp` or `/dev/shm` with anything, and with `REDDINGTON_SANDBOX_NETWORK=off` reach any network. |

The official container image runs as root, so it gives `user`; `namespaces` there needs the container to be allowed to mount (`--cap-add SYS_ADMIN` or a VM). The level in force is in **System Health** ("Agent sandboxes") and in `GET /api/system/health` under `protection.sandbox`.

| Variable | Default | Meaning |
| --- | --- | --- |
| `REDDINGTON_SANDBOX_SCOPE` | `shared` | `run` gives every agent the sandbox of its run. |
| `REDDINGTON_SANDBOX_REQUIRE` | `none` | Lowest isolation `shell_run` may run at (`none`, `user`, `namespaces`). Below it the tool is refused; the level is never lowered in silence. It also applies to the shared folder, which is `none`. |
| `REDDINGTON_SANDBOX_NETWORK` | `on` | `off` gives each command an empty network. Needs `REDDINGTON_SANDBOX_REQUIRE=namespaces`. |
| `REDDINGTON_SANDBOX_UID_BASE` | `61000` | First of the 1000 Linux user ids given to sandboxes. No account of the machine may use that range. |
| `REDDINGTON_SANDBOX_MAX_MB` | `512` | Disk allowance of one sandbox. Past it, `shell_run` and `fs_write` are refused until the sandbox is removed. |
| `REDDINGTON_SANDBOX_IDLE_HOURS` | `24` | A sandbox no tool used for this long is removed, with the server idle or not. |

A value that is not understood stops the server, the worker and `reddington run` at start.

**Seeing and removing sandboxes.** System Health lists the open sandboxes with their isolation, size and last use, and removes one on request. The API is `GET /api/sandboxes`, `GET /api/sandboxes/{key}?path=` (a folder's listing) and `DELETE /api/sandboxes/{key}` (stops what it runs, deletes the folder, frees its user id; recorded in the audit log). Viewers can read, editors can remove.

**For the operator.**
- The folders above `REDDINGTON_AGENT_WORKSPACE` must let other users pass (`chmod o+x`); the server says which one does not.
- The database file is now created, and reset at every start, with mode `0600`, and the file vault folder with `0700`.
- A run paused longer than the idle time (a `human_input` step, for example) loses its sandbox's files.
- What this does not do is listed in section 10 of `docs/OPERATIONAL_PROTECTION.md`. In short: no memory limit, no kernel-enforced disk quota, and files of the machine that any user may read stay readable at `user` level.

## Phase 54 compute hosts over SSH

SQLite `user_version` becomes 63 (two tables, `compute_hosts` and `compute_sessions`); workflows stay on `schema-26`. Threat model, tests and limits: section 11 of `docs/OPERATIONAL_PROTECTION.md`.

A compute host is a machine you already have — a GPU box under a desk, a server — that agents may use for a while. Reddington reaches it with the system's `ssh` client; nothing is installed on the host.

**Registering a host** (owner; Explorer > Integrations > Compute hosts):

1. On the Reddington server, keep a private key file with mode `600` and put its path in an environment variable, for example `COMPUTE_GPU_KEY_FILE=/run/secrets/gpu_box_ed25519`. Add the matching public key to `~/.ssh/authorized_keys` of a dedicated user on the host.
2. In the form, give an id, the host's name or address, the port, that user, the variable's **name**, and a folder on the host for session files. The key and its path are never stored or shown; the row says `SET`, `MISSING ENV` or `MISSING FILE`.
3. **Scan key** asks the host for its public key and shows the fingerprint. Compare it with the machine's own (`ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub`) and confirm: the key is then pinned. From then on a host that answers with another key is refused. **Test** connects and reports the system, the processor count and the GPUs `nvidia-smi` lists.

**Sessions.** Nothing runs on a host outside a session, and only a person opens one: **Start session** (or **Grant**, when an agent asked) with a number of minutes up to the host's ceiling. A host has one session at a time. It ends when a person presses **Stop session**, when its time is up, or when nothing used it for the host's idle time (15 minutes unless set); the janitor does the last two on its timer, with the server idle. Ending a session stops, on the host, the jobs it started and a command that had not returned yet. If the host cannot be reached then, or the server goes down mid-way, the stop is retried for an hour.

**Agent tools.** Add them to an agent node's allowed tools; the editor's hint lists them.

| Tool | Effect | What it does |
| --- | --- | --- |
| `compute_hosts` | read | Hosts of the workspace and whether a session is open or asked for. |
| `compute_request` | write | Leaves a request (reason, minutes) for a person. It never opens a session. |
| `compute_run` | exec (`full_access`) | Runs a shell command in the session's folder on the host, up to 300 s, and returns the tail of its output. With `"detach": true` it starts a job and returns its id. |
| `compute_logs` | read | The tail of a job's output and whether it still runs. |
| `compute_push` / `compute_pull` | write | Copies one file (up to 64 MiB) between the agent's tool workspace, or its sandbox, and the session's folder. Paths are relative on both sides. |

Each session works in `<folder>/s-<session id>` on the host, created with mode `700`. Its files stay there after the session ends: pull what you need, and clear the folder on the machine when it grows.

**API.** `GET /api/compute` (hosts and recent sessions); `POST /api/compute/hosts`, `DELETE /api/compute/hosts/{id}`, `POST /api/compute/hosts/{id}/scan` and `/test` (owner); `POST /api/compute/sessions` (`host_id`, `minutes`), `POST /api/compute/sessions/{id}/deny`, `/stop` and `/run` (editor). All take `?workspace_id=`; a session is reachable only inside its workspace. Opening, denying and ending a session are written to the audit log.

**For the operator.**
- The server needs `ssh` and `ssh-keyscan` (`openssh-client`; the Docker image now has it). The host needs a POSIX `sh` and `timeout`, `setsid`, `nohup`, `tail`, `tr` and `grep` — any current Linux. macOS hosts were not tried and lack `timeout` and `setsid` by default.
- A command runs as the registered user with everything that user may do on the host. Use a user made for this, without `sudo`.
- One call opens one SSH connection: about 225 ms for an empty command to the same machine (median of 40, twice). A remote host adds its network round trips.

## Phase 55 GPU rental on your own provider account

SQLite `user_version` becomes 64 (two tables, `compute_providers` and `compute_rentals`); workflows stay on `schema-26`. Threat model, tests and limits: section 12 of `docs/OPERATIONAL_PROTECTION.md`.

A rental provider is a cloud that rents machines by the hour through an HTTP API, on **your** account and at **your** cost. Reddington has no account of its own anywhere and adds no fee. It was built and tested against a stand-in provider; no real provider was called. Expect to adjust the manifest the first time, and watch the provider's console while you do.

**Describing a provider** (owner; Explorer > Integrations > GPU rental). Paste a JSON description; **Example** fills in a skeleton.

| Field | Meaning |
| --- | --- |
| `id`, `name` | How it is listed. The provider also stands as a compute host with this id. |
| `api_key_env` | The NAME of the server environment variable that holds the API key. `auth_header` (default `Authorization`) and `auth_prefix` (default `Bearer `) say how it is sent. |
| `manifest.base_url` | The API's `https://` address. |
| `manifest.create` / `status` / `destroy` | One call each: `method`, `path`, optional JSON `body`. `{{name}}` is the label Reddington gives the instance (`reddington-<id>-<n>`), `{{id}}` the instance id, `{{minutes}}` the approved time. `status` and `destroy` must name `{{id}}`. |
| `manifest.id_path` | Where the create answer carries the instance id, as a dotted path (`data.id`, `instances.0.id`). |
| `manifest.state_path`, `ready_values`, `gone_values` | Where the status answer carries the state, which values mean "accepts SSH" and which mean "no longer exists". HTTP 404 always means gone. |
| `manifest.host_path`, `port_path` | Where the status answer carries the SSH address and, if not 22, the port. |
| `manifest.hourly_usd_path` | Optional: where the status answer carries the price. If it is higher than `hourly_usd`, the instance is destroyed at once. |
| `manifest.start_minutes`, `poll_seconds` | How long an instance may take to accept SSH before it is destroyed (default 15), and how often its status is read (default 5 s). |
| `hourly_usd` | The price per hour you saw at the provider for what `create` asks for. Every amount shown is this price times time. |
| `max_session_usd`, `max_month_usd` | Your ceilings. Both are required. An approval is compared with the session's minutes **plus** the start allowance. |
| `username`, `identity_file_env`, `workdir`, `max_minutes`, `idle_minutes` | As for a compute host (Phase 54): the Unix user of the image, the NAME of the variable with the private key's path, a folder for session files, and the session's limits. The matching public key must be the one the provider puts on new instances. |

A key pasted anywhere in the description is refused. `allow_private_hosts` exists for tests against a local stand-in; leave it out.

**Renting.** **Rent** (or **Review price**, when an agent asked) asks for the minutes and shows a card: the hourly price, the cost of the session, the most it can cost before the destroy is asked for, and both ceilings with what the month has used. Only confirming the card rents. The row then shows `starting`, and `RENTED` with the session's end time once the machine accepts SSH with your key. From there it is a compute session: `compute_run`, `compute_logs`, `compute_push` and `compute_pull` work as on any host.

**The host key.** A new machine has a new host key that nobody could have compared beforehand. Reddington takes the key the address presents at first contact, pins it for the life of that instance, and forgets it when the instance is destroyed. The address itself comes from the provider's API over HTTPS with your key.

**Ending.** **Stop and destroy**, the session's time, or its idle allowance end the session; its jobs are stopped and the destroy call is sent. The rental is `destroyed` only when the provider says so (a 404, or a state in `gone_values`). Until then the row reads `DESTROY NOT CONFIRMED`, keeps counting, shows the provider's last answer, and the call is repeated on every janitor pass, also after a restart. Nothing else can be rented from that provider meanwhile. If it stays that way, destroy the instance in the provider's console: it is the one named in the row.

**What an agent can do.** `compute_hosts` shows a rental provider with `rented: {hourly_usd, max_session_usd}`; `compute_request` leaves a request with a reason and minutes. Neither calls the provider.

**API.** `GET /api/compute/providers` (providers with this month's amount, and recent rentals); `POST /api/compute/providers`, `DELETE /api/compute/providers/{id}` (owner); `GET /api/compute/providers/{id}/quote?minutes=N` (the card); `POST /api/compute/rentals` with `provider_id`, `minutes` and `accept_usd` (the card's `max_usd`); `POST /api/compute/rentals/{id}/stop` (editor).

**For the operator.**
- Amounts are the declared price times the time between the create call and the confirmed destroy. The provider's bill is the truth: minimum billing periods, storage, network and taxes are not known here.
- The monthly ceiling counts calendar months in UTC and only what was rented through Reddington.
- If the server stops while the provider is answering the create call, the instance's id is never learned. The rental is then marked `failed` with a note to look for its label in the provider's console.
- While the server is down nothing is destroyed. It catches up at the next start; a session past its time is ended then.

## Phase 56 harness sessions in chat

SQLite `user_version` becomes 65 (one table, `chat_harness_sessions`); workflows stay on `schema-26`. Decision: `docs/decisions/0024-harness-sessions-in-chat.md`. Threat model, tests and limits: section 13 of `docs/OPERATIONAL_PROTECTION.md`.

A harness is a coding agent shipped as a command-line program that speaks the Agent Client Protocol (ACP): JSON-RPC, one message per line, on its standard streams. Reddington starts it for a chat thread and shows what it does. It was built and tested against a stand-in harness (`tests/fake_acp_harness.py`); no real harness was installed or run.

**For the operator: defining harnesses.** Write a file and name it in `REDDINGTON_HARNESSES`. It is read once, at start; a file that does not validate stops the start with the reason.

```json
{"harnesses": [
  {"id": "coder", "name": "Coder", "command": ["/usr/local/bin/coder-acp", "--stdio"],
   "env": ["CODER_API_KEY"], "turn_seconds": 600}
]}
```

| Field | Meaning |
| --- | --- |
| `id` | What a model provider refers to. `hermes_acp` is reserved for the pinned Hermes route. |
| `command` | An absolute program path and its arguments. It must be executable by the sandbox's user, so not under a private home or `/tmp`. |
| `env` | NAMES of variables of this server passed to the harness. Whatever the harness runs can read them. |
| `turn_seconds` | The longest one turn may take (10–1800, default 600). |

| Variable | Default | Meaning |
| --- | --- | --- |
| `REDDINGTON_HARNESSES` | unset | The file above. Unset: no harness exists. |
| `REDDINGTON_HARNESS_REQUIRE` | `user` | Lowest isolation a harness may run at: `none`, `user` or `namespaces`. `user` and above need the server to run as root. The stricter of this and `REDDINGTON_SANDBOX_REQUIRE` applies. |
| `REDDINGTON_HARNESS_IDLE_DAYS` | 14 | A thread's sandbox is removed after this long without a turn (1–365). The thread and its messages stay. |

`REDDINGTON_AGENT_WORKSPACE` must be set: thread sandboxes live under `.sessions/` in it. With `REDDINGTON_SANDBOX_NETWORK=off` a harness has no network either, so one that calls a hosted model will not work.

**Using one.**

1. Under Model providers, add a provider of kind ACP whose harness is an id from the file (owner).
2. In Chat, open a thread, choose **Direct Model**, and pick the provider: it is listed as `name · harness`. Providers whose harness this server does not define, or whose program is missing, are not listed.
3. The **Harness** field sets what the harness may do without asking: *refuse requests* (`plan`), *ask me* (`manual`, the default), *ask before running* (`auto`), *allow requests* (`full_access`).
4. Send a message. Text streams in; each tool call is a pill (`•` running, `✓` done, `✕` failed). When the mode leaves a request to you, a card in the thread offers **Allow once** and **Refuse**; the turn waits for it. **Stop** ends the turn.

**What a thread keeps.** Its sandbox holds the files the harness wrote; the System Health panel lists it with the other sandboxes. If the harness can reopen its own session it does, and the conversation continues there; if not, the thread's persona and the last 8,000 bytes of its text are sent as context each turn. A fork is a new thread with a new sandbox and a new harness session. Deleting the thread removes its sandbox.

**API.**

| Call | Role | What it does |
| --- | --- | --- |
| `GET /api/harnesses` | viewer | Harness ids and names, whether each program is there, variable names with `SET` or `MISSING ENV`, the isolation required and offered. Never a command or a value. |
| `GET /api/chat/sessions/{id}/harness` | viewer | The thread's harness, mode, turns, whether a turn is running, and the request waiting for an answer. |
| `PATCH /api/chat/sessions/{id}/harness` | editor | `{"permission_mode": "plan"\|"manual"\|"auto"\|"full_access"}`. Refused (409) while a turn runs. Audited. |
| `POST /api/chat/sessions/{id}/harness/permissions/{request_id}` | editor | `{"allow": true\|false}`: answers a waiting request, once. |
| `POST /api/chat/sessions/{id}/messages/stream` | editor | As before. For a harness thread the stream adds `harness`, `session`, `thought`, `tool`, `plan`, `permission`, `permission_resolved`, `notice`. Without a stream nobody can answer a request, so the non-streaming endpoint returns a fixed reply saying so. |

**Limits to know.**
- One turn per thread at a time; sending, deleting the thread, changing its mode or removing its sandbox while one runs answers 409.
- A turn ends when the stream closes. Closing the tab stops the harness.
- A reply longer than 16,384 bytes is cut and says so; at most 64 tool calls are stored with a message.
- Attachments reach the harness as extracted text. Images are not sent.
- Chat turns are not metered: the run ceilings of Phase 52 apply to workflow runs, not to a harness's own model calls, which are billed by its provider to the key you gave it.
- Other places that take a model provider (arena, eval suites, compare, crew, router, the workflow model node) still refuse an ACP provider.

## Phase 57 list operations on the transform node

The `transform` node works on lists as well as on objects. Open the node (double-click), choose an **Operation** under **Lists**, and the editor shows only the fields that operation reads. Choosing one raises the workflow to schema 27; a workflow that uses none stays on the schema it had.

Every list operation reads the list at **Array path** (for example `["orders"]`, or `["body_json_or_text", "items"]` after an `http` node) and writes its result back to the same place, or to **Output field** when you name one, so the original list stays for a later node.

| Operation | Fields | Result |
| --- | --- | --- |
| `sort` | Sort by field (empty: the item itself), Order | the list, ordered |
| `limit` | Keep how many (1–10,000), Keep from the start or the end | the first or last N |
| `dedupe` | Compare by fields (empty: the whole item) | the first of each |
| `summarize` | Group by field (optional), Aggregations | one object, or one row per group |
| `split_out` | List field to split | one row per element, the other fields repeated |

An aggregation is `{"function": ..., "field": ..., "as": ...}`. The functions are `count` (rows; with a field, rows where it has a value), `count_unique`, `sum`, `avg`, `min`, `max` and `collect` (the values as a list). Every function but `count` needs a field.

```json
{"id": "by_city", "kind": "transform", "transform": {
  "operation": "summarize", "array_path": ["orders"], "group_by": "city", "output_field": "by_city",
  "aggregations": [{"function": "count", "as": "orders"}, {"function": "sum", "field": "total", "as": "revenue"}]}}
```

What to expect:

- Sorting is stable. Numbers come before text, text before booleans, those before lists and objects. An item whose field is missing or null goes last, ascending or descending.
- Groups come out in the order their first row appeared. A row without the group field is in the group `null`.
- `sum` and `avg` count numbers only; text that looks like a number is not a number. `avg` of nothing is `null`.
- `split_out` gives no row for an empty list, and leaves a row alone when the field is not a list.
- Each step's output carries `transform_count`, `{"in": 6, "out": 2}`: what went in and what came out.
- A value at the array path that is not a list fails the step (the run goes to the dead-letter queue as any failed step does). An empty list succeeds with an empty result.

Limits:

- A step carries one payload of at most 64 KiB. These operations work on a list inside it; they do not page through thousands of rows. For larger data use a `data_table` node and query it.
- A document that uses a list operation with `schema_version` 26 or lower is refused, with the version it needs. Documents of schema 1–26 stay valid and run as before.
- Dates, hashing and operations on two lists arrived later, with schema 28 (Phase 59 below).

## Phase 58 words that contain a key prefix

Reddington refuses or redacts text that looks like a credential before storing it: chat messages and titles, transform and template output, knowledge documents, eval output, run event previews, and what the guardrail node passes on. Until this phase the rule for API keys was "contains `sk-`", which is also true of `task-1`, `risk-free`, `disk-usage`, `Flask-Login` and `mask-image`.

The rule is now: `sk-` counts where a key could start — at the start of the text or after a character that is not a letter or a digit — and only when a letter or digit follows. The guardrail node applies the same boundary to its prefixes (`sk-`, `rk-`, `ghp_`, `xoxb-`, `xoxp-`, `AKIA`), so `risk-assessment` and `framework-agnostic` pass through whole (they used to come out as `ri[REDACTED_SECRET]` and `framewo[REDACTED_SECRET]`).

What still stops or is replaced, as before: `sk-…` after a space, a quote, `=` or `:`; `api_key=`; `authorization:`; `Bearer ` followed by anything.

What this check never covered, and still does not:

- A workflow document is not scanned as a whole. A literal key typed into a `set` field or an `llm` prompt is saved as typed.
- A run keeps the input it was started with, whatever it contains.
- The words `Bearer ` and `authorization:` are matched anywhere, so a sentence about "Bearer tokens" can still be refused.

Keep keys out of documents: name an environment variable in a credential profile and let the node resolve it at run time.

## Phase 59 dates, hashes, encodings and two lists on the transform node

Eleven more operations of the `transform` node, in three groups of the **Operation** list. The editor shows only the fields the chosen one reads, and choosing one raises the workflow to schema 28; a workflow that uses none of them is untouched. Each writes its result to **Output field** and leaves the rest of the payload as it was.

**Dates.** A date is read from ISO 8601 text (`2026-01-31`, `2026-01-31T10:15:30-03:00`, `…Z`; without an offset it is UTC) or from a number: seconds since 1970, or milliseconds when the number is too large to be seconds. It is written as ISO 8601 in the offset it was read in, or in **UTC offset** when you give one, or with **Format**.

| Operation | Fields | Result |
| --- | --- | --- |
| `date_now` | Format, UTC offset | the server's clock when the step runs |
| `date_format` | Date path, Format, UTC offset | the same instant, written another way |
| `date_add` | Date path, Amount (negative subtracts), Unit | the moved date |
| `date_diff` | Start date path, End date path, Unit | a number: end minus start |
| `date_extract` | Date path, Part | a number: year, quarter, month, ISO week, day, day of year, weekday (1 Monday – 7 Sunday), hour, minute, second, millisecond, timestamp |
| `date_round` | Date path, Unit, Round down, up or to the nearest | the start of the second … year |

Format tokens: `yyyy yy`, `MMMM MMM MM M`, `dd d`, `EEEE EEE`, `HH H` (24 h), `hh h` with `a` (AM/PM), `mm m`, `ss s`, `SSS`, `ZZ` (`-03:00`), `ZZZ` (`-0300`), `X` (seconds since 1970), `x` (milliseconds). Letters are tokens: put words between single quotes, `dd/MM/yyyy 'às' HH:mm`.

- Adding months or years keeps the time of day; a day the month does not have becomes its last day (31 January + 1 month is 28 February).
- `date_diff` in months or years counts whole calendar steps; in shorter units it may return a fraction (36 hours is 1.5 days).
- Weeks start on Monday, and week numbers are ISO 8601.
- **Time zones in date steps.** An offset is fixed, `-03:00`. Since Phase 79 the same field also takes a zone name such as `America/Recife`, read from the system's time zone database, and then daylight saving is applied (see that section); before it, a zone name was refused. Month and weekday names are English.
- Years 1 to 9999. A result outside them fails the step.

**Hash and encode.**

| Operation | Fields | Result |
| --- | --- | --- |
| `hash` | Path of what to hash, Algorithm (SHA-256, SHA-384, SHA-512), Written as hex or base64, HMAC key variable (optional) | the digest as text |
| `encode` | Text path, Codec (base64, base64url, hex, URL; encode or decode) | the text, encoded or decoded |
| `uuid` | — | a random version-4 id |

- Text is hashed as its UTF-8 bytes. Anything else (a number, a list, an object) is hashed as its compact JSON with object keys in alphabetical order, so the same object always gives the same digest.
- **HMAC key variable** holds the NAME of an environment variable on the server, for example `WEBHOOK_SIGNING_KEY`. The workflow never holds the key: a value typed there is refused when you save, and a variable that is not set fails the step instead of signing with an empty key. An editor who can save workflows can name any variable of the server, as with credential profiles.
- `base64url` is written without padding. Decoding refuses malformed text and bytes that are not UTF-8 text.
- There is no MD5 or SHA-1 and no signing with private keys (RSA, ECDSA, JWT).
- `date_now` and `uuid` give a new value on every run, including a replay.

**Two lists.** Both lists live in the step's payload: **First list path** and **Second list path** (for example the outputs of two earlier nodes, `["orders_api", "body_json_or_text"]` and `["customers", "rows"]`).

| Operation | Fields | Result |
| --- | --- | --- |
| `merge_lists` | How to join, Match rows on fields (not for append) | one list |
| `compare_lists` | Match rows on fields | `{only_in_first, only_in_second, same, different}` |

| How to join | Result |
| --- | --- |
| append | the first list, then the second |
| combine | one merged row per pair that matches (an inner join) |
| enrich | every row of the first list, merged with its matches when it has any (a left join) |
| keep matches | the rows of the first list that have a match, unchanged |
| keep non-matches | the rows of the first list that have none |

```json
{"id": "joined", "kind": "transform", "transform": {
  "operation": "merge_lists", "array_path": ["orders"], "other_path": ["customers"],
  "mode": "enrich", "keys": ["customer"], "output_field": "joined"}}
```

- Rows match when every key field (up to eight) is present, not null and equal. `1` and `"1"` are not equal. A row without a key field, or one that is not an object, matches nothing.
- Where both rows have a field, the merged row keeps the second list's value.
- A first row with several matches gives several rows; a join that would produce more than 10,000 rows fails the step.
- `compare_lists` pairs each first row with the first second row that has its keys; `different` holds both, `{"first": …, "second": …}`.
- `merge_lists` without an output field replaces the first list; `compare_lists` needs one.
- `transform_count` reports the sizes: `{"in": 3, "other": 3, "out": 3}`, or the four counts of a comparison.
- This joins two lists inside one payload. Joining two *branches* of a workflow is still the `join` node; there is no SQL mode.

What fails the step (the run goes to the dead-letter queue) rather than writing `null`: a value that is not a date, text that does not decode, nothing to hash, a path that holds no list. Results still pass the check for text that looks like a credential, as every transform output does.

## Phase 60 stopping a run with an error and answering a webhook

Two more operations of the `transform` node, under **Flow** in the **Operation** list, and one field on the webhook trigger. Using any of them raises the workflow to schema 29.

**Stop with an error** (`stop_error`). Put it on the branch where the workflow must not go on — typically after a `condition` node. **Error message** is required and may use `{{input.field}}`.

```json
{"id": "no_total", "kind": "transform", "transform": {
  "operation": "stop_error", "template": "order {{input.order.id}} has no total"}}
```

- The run ends as a failed run: the step reads `stopped: order A-17 has no total`, the steps after it are cancelled, the dead-letter queue lists the run with that message, and the error workflow (if the workflow names one) fires.
- It is never retried, even when the node has a retry policy.
- **On error** on the node still applies: with *continue* the run goes on and the next step receives `error_code: "stopped: …"`.
- In plan mode nothing stops; the step's output shows `stop_error` with the message the run would stop with.
- The message is clipped to 240 characters. A message that would contain something shaped like a credential is not stored.

**Why a step failed.** A transform step that fails now shows its reason after the code, in the node's OUTPUT panel, in the run view and in the dead-letter queue: `invalid_output: date_format found no date at order.placed`.

**Answer a webhook** (`respond`). On the trigger, set **Answer the caller**:

| Answer the caller | The caller receives |
| --- | --- |
| when the run ends, with a summary of it | `200` and `{ok, run_id, status, outputs, …}` — what webhooks always did, and the default |
| at once, before the run | `202` and `{ok, run_id, status: "queued"}`; the run goes on by itself |
| when a respond step finishes | what the respond step wrote, as soon as it has run; the workflow may go on |

A respond step is a transform node with the operation `respond`:

| Field | Meaning |
| --- | --- |
| Status code | 200 to 599 (default 200). 204 and 304 are sent without a body |
| Body from path | a value of the payload, sent as JSON |
| Body text | a template, sent as plain text. Give a path or a text, not both; neither means no body |
| Sent as | automatic, JSON, plain text, or HTML page |
| Response headers | up to 16, as JSON; a value may use `{{input.field}}` |

```json
{"id": "created", "kind": "transform", "transform": {
  "operation": "respond", "status_code": 201, "value_path": ["order"],
  "headers": {"X-Order": "{{input.order.id}}"}}}
```

- Put a respond step on each branch that should answer; the one that runs answers. If two have finished at the same moment, the one earlier in the document answers.
- A redirect is a status 301–308 with a `Location` header. The address must start with `http://` or `https://`.
- The step's output carries `webhook_response` (status, type, headers, body), so the OUTPUT panel shows exactly what was sent. A manual run just records it.
- If the run fails or stops before any respond step, the caller receives `500` and `{"code": "run_failed", "run_id": …}`. The reason is not sent; look the run up in the Studio. If the run ends without reaching a respond step, the caller receives the summary. If nothing has answered after 20 seconds, the caller receives `504` with the run's id and the run goes on.
- The trigger's history records the fire when the run ends, which can be after the caller was answered. A run that outlives its answer by more than ten minutes is recorded as failed there, whatever it does afterwards.

Safety:

- `Set-Cookie`, `Content-Type`, `Content-Security-Policy`, `Cache-Control`, `WWW-Authenticate`, connection and proxy headers cannot be set; saving the workflow refuses them.
- A header value filled from the payload must be printable ASCII on a single line; anything else fails the step, so a caller cannot add headers of their own to the reply.
- Every reply under `/api/webhooks/` is sent with a sandbox policy. An HTML page is therefore shown in an origin of its own, with inline styles and images but **no scripts and no forms**: it cannot read the Studio's session or call the Studio's API. Serve interactive pages from somewhere else and redirect to them.
- Replies are never cached (`Cache-Control: no-store`).

Limits: no binary files and no JWT in replies; no CORS preflight (`OPTIONS`); the 20-second wait is fixed; a run that pauses on a `human_input` step answers `504`.

## Phase 61 what the n8n converter reads, and cron lists and ranges

**Explorer > Integrations > Convert an n8n workflow** (or `POST /api/integrations/n8n/convert` with `{"workflow": <export>, "save": true}`). Paste an exported workflow, preview, read the list of things to review, then import. The workflow arrives in plan mode: nothing runs for real until you have reviewed it and changed the permission mode.

The summary line reads `7 of 10 nodes converted · 1 kept as placeholders · 2 notes left out · 6 to review`.

| n8n node | Becomes |
| --- | --- |
| Manual Trigger | manual trigger |
| Webhook | webhook trigger: path, method, **Answer the caller** from the response mode (`onReceived` → at once, `responseNode` → when a respond step finishes; `lastNode` → a summary, with a note) |
| Schedule Trigger | schedule trigger: `@every 15m`, or a cron line for "at a time of day / week / month" and for cron expressions |
| HTTP Request | `http` with URL, query, headers and JSON body |
| Set / Edit Fields | `set` for fixed values, then one template step per field that reads the payload |
| If | `condition` (`true` / `false` branches kept); a single `contains` test becomes a `switch` with one rule. Since Phase 80, several tests joined by AND or OR, and "starts with", "ends with", "is empty", "is not empty", stay on one `condition` |
| Switch (rules) | `switch`, one branch per rule plus the fallback |
| Merge | `join`, one input per connected input of the Merge (since Phase 81); with fewer than two connected inputs, a pass-through |
| AI Agent, Basic LLM Chain, OpenAI "message a model" (since Phase 84) | `llm`, with the model connected under the node read for its provider; tools and memory are reported, not carried over |
| Sort, Limit, Remove Duplicates, Summarize, Split Out, Filter | `transform` list operations |
| Date & Time | `transform` date operations |
| Crypto | `hash` (SHA-256/384/512, plain or HMAC) and `uuid` |
| Stop and Error | `stop_error` |
| Respond to Webhook | `respond`: text, a field as JSON, no data, or a redirect, with status and headers |
| Wait | `wait` |
| No Operation, Sticky Note | left out; the flow passes through a no-op |
| Code, Function | a Python `code` node to rewrite |
| anything else | a labelled `set` placeholder, listed for review |

What to check after importing:

- **Expressions.** Only expressions that read a field of the current item are converted (`$json.a.b`, `$json["a"]`). Anything that calls a function, does arithmetic or reads another node is reported and left for you.
- **Lists.** n8n passes many items from node to node; Reddington passes one payload, and a list is one of its fields. Converted list steps point at a field named `items`: change **List path** to the field that holds your list.
- **The webhook's payload.** n8n puts the request under `body`, `query` and `headers`. Here the fields of a JSON body are at the top of the payload and the rest is under `webhook`.
- **Secrets.** Nothing shaped like a credential is copied, and no header that carries one. Attach a credential profile; for an HMAC step, put the secret in an environment variable of the server and write its name in **Key variable** (the converter writes `N8N_HMAC_KEY`).
- **Time.** A schedule (since Phase 78), a date step (since Phase 79) and `$now` in an expression (since Phase 83, written as `$now | date_in: "<zone>"`) keep the n8n workflow's time zone, where this system knows the zone; otherwise `$now` stays in UTC and the report says so.
- **Text comparisons** are exact; n8n's "ignore case" option is reported.
- **Every node has one incoming connection.** A second connection into a node is dropped and reported; use a `join` node to bring branches together. A Merge node is converted into one (see Phase 81), and its output is not n8n's: the next step has to be pointed at `inputs`.

The converter was written from the shape of exported files and checked against example exports from n8n's public documentation. It has not been checked against exports from every n8n version; older node versions may be read as placeholders.

**Cron lines** now take lists and ranges in every field:

| Line | Fires |
| --- | --- |
| `0 9 * * 1-5` | 09:00 Monday to Friday |
| `5 8 * * 1,3` | 08:05 on Monday and Wednesday |
| `0-30/10 6 * * *` | 06:00, 06:10, 06:20, 06:30 |
| `0 0 1,15 * *` | midnight on the 1st and the 15th |

Sunday is `0` or `7`. Month and weekday names and a time zone are read since Phase 78 (see that section); without a zone, times are UTC. When both the day of the month and the weekday name values, either one matching is enough, as in cron (`0 9 13 * 5` is the 13th and every Friday). `*/N` counts from the field's first value, so `*/2` in the day field is the 1st, 3rd, 5th and so on.

## Phase 62 functions in templates

A template token is a value and, after a `|`, functions that change it: `{{input.name | trim | upper}}`. Functions run left to right. Arguments go after a colon, separated by commas; texts in quotes.

In the node editor, click **{x}** beside a field to open **Map Data**. Pick a field, then, with the cursor still in that `{{field}}`, pick a function from the **Functions** groups. The preview at the bottom shows the result and follows what you type.

| Group | Function | Example | Result |
| --- | --- | --- | --- |
| Text | `upper`, `lower`, `capitalize`, `trim` | `{{input.name \| trim \| capitalize}}` | `Ana souza` |
| Text | `replace: "from", "to"` | `{{input.sku \| replace: "-", "_"}}` | `a_1` |
| Text | `truncate: n`, `slice: start, count` | `{{input.note \| truncate: 80}}` | first 80 characters |
| Text | `split: ","` | `{{input.csv \| split: "," \| length}}` | number of parts |
| Text | `url_encode` | `?q={{input.q \| url_encode}}` | `?q=a%26b%20c` |
| Text | `length` | `{{input.items \| length}}` | characters, items or fields |
| Text | `default: value` | `{{input.email \| default: "none"}}` | `none` when missing or empty |
| Text | `json` | `{{input.customer \| json}}` | the value as JSON |
| List | `first`, `last`, `reverse` | `{{input.items \| first \| json}}` | first item |
| List | `join: ", "` | `{{input.tags \| join: " / "}}` | `vip / br` |
| List | `pluck: "field"` | `{{input.items \| pluck: "sku" \| join}}` | `a-1, b-2` |
| List | `sum`, `min`, `max` | `{{input.items \| pluck: "price" \| sum}}` | `25.5` |
| List | `keys` | `{{input.customer \| keys \| join}}` | field names |
| Number | `plus`, `minus`, `times`, `divided_by`, `modulo` | `{{input.total \| times: 1.2}}` | arithmetic |
| Number | `round: places`, `floor`, `ceil`, `abs` | `{{input.total \| round: 2}}` | `30.6` |
| Number | `number` | `{{input.text \| number \| plus: 1}}` | a text read as a number |
| Date | `date: "format"` | `{{input.created \| date: "dd/MM/yyyy"}}` | `09/03/2026` |
| Date | `date_add: amount, "unit"` | `{{$now \| date_add: 7, "day" \| date: "yyyy-MM-dd"}}` | a week from now |
| Date | `date_in: "zone"` (Phase 83) | `{{$now \| date_in: "America/Sao_Paulo" \| date: "HH:mm"}}` | the time in São Paulo now |

Also new:

- `{{$now}}` is this instant in UTC (`2026-03-09T14:05:00Z`); `{{$today}}` is the day (`2026-03-09`).
- `{{input.items.0.name}}` reads an item of a list by its position, counted from 0.

Rules worth knowing:

- A token that cannot be worked out is left in the text as it was written: an unknown function, a function given the wrong kind of value (`upper` on a list), a division by zero, a text that is not a date. The preview lists it under **Unresolved**.
- A missing field takes its `default` and has `length` 0; most other functions leave the token as written.
- Whole numbers stay whole (`7 | plus: 3` is `10`, `7 | divided_by: 2` is `3.5`). A text is not a number until `number` reads it.
- The result of a template is text. `{{input.items | length}}` writes `2` as text into a transform's output field.
- Up to 8 functions in a token; a result is at most 16 KiB of text or 1,000 items.
- A value shaped like an API key is never passed through a function.
- Date formats are the ones of the `date_format` operation (`yyyy MM dd HH mm ss`, `MMMM`, `EEEE`, …); units are second, minute, hour, day, week, month, year. Dates are read and written in UTC unless the text carries its own offset.
- Condition and switch nodes compare fields, not templates: to compare a worked-out value, write it with a template step first.

`GET /api/expressions/functions` returns the list the picker shows.


## Phase 63 fixes from the review of the whole codebase, part 1: the runtime

Every file under `src/`, `web/`, `integrations/` and `studio/` was read for defects. This part fixes the runtime ones: what crashed the server, cut or lost data, ran a step twice, or reported a result it did not have. `CHANGELOG.md` lists each fix. What changes for someone using the Studio:

- **Long answers arrive whole.** Router, crew, compare, Arena and agent answers, code results, loop items and human-input values are no longer cut at 240 characters. The limits are now 8,192 characters for a router, compare, Arena or agent answer and 2,000 for one crew turn.
- **A step sees its own run only.** `{{node_id.field}}` at run time reads what that node produced in this run. A node that has not run yet in this run reads as missing (the token stays in the text), where it used to be filled from an earlier run. The **Map Data** preview still shows the latest output of any run, so a field can be picked before the workflow has run again.
- **Cron.** `*/N` counts from the field's first value. When both the day of the month and the weekday name values, either one matching fires the schedule, as in cron. This is a change: until now both had to match. A schedule that can never fire (`0 0 31 2 *`) can be saved in a workflow, and is refused with `cron expression has no upcoming fire time` when its trigger is registered.
- **Published APIs.** A caller of `POST /v1/chat/completions` must read the status: `504` with `error.code = "run_unfinished"` means the run is still going (its id is in `reddington_run_id`; read it later from `GET /api/runs/{id}`), and `502` with `run_failed` means it ended without succeeding. `POST /api/run/{slug}` answers `202` with `output: null` for a run that is still going.
- **Workflow tests.** `contains` and `not_contains` now search everything the run produced and nothing of the test's own input. A test that only passed because the needle was in its input will now fail, and that is the correct result; since the publish gate relies on these tests, run each suite once after upgrading.
- **Guardrail.** A pattern that cannot be run to the end of a long text now fails the step (`invalid_output`) where it used to let the rest of the text through unchecked. Prefer patterns without a leading `.*`.
- **Costs.** Totals no longer count one model call once per downstream node, so the figures in Analytics drop to what was actually spent. `month_cost_usd` is the spend of runs started in the current calendar month (UTC), and the monthly budget is measured against it.
- **Dead-letter queue and approvals.** A deleted entry stays deleted. Cancelling a run closes its open approval requests, and the inbox shows the step as the run will execute it.

Not changed in this part, and still open: the security findings (code-node sandbox, file tools and links, redirects carrying credentials, the Docker ports), the editor findings, and the smaller ones. They are fixed in the parts that follow.

## Phase 64 fixes from the review of the whole codebase, part 2: security

`CHANGELOG.md` lists each fix. What changes for someone using or running the Studio:

- **Code node scripts.** A script may use `json`, `math`, `re`, `datetime`, `statistics`, `collections` and `itertools`, as before, and now `strftime` and `strptime` work. Refused before the script runs: an attribute that starts with an underscore (except a named tuple's `_asdict`, `_replace`, `_fields`, `_make`), a class definition, and `.format(...)` on anything but a text written in the script (`"{} of {total}".format(1, total=3)` is fine; `template.format(x)` is not: use an f-string). A script cannot read the server's environment, open a file, start a process, reach the network or import any other module. This is three walls inside one Python process, not a separate machine: treat a workflow from someone you do not trust as code you are about to run, and read its code nodes first.
- **Docker.** `docker compose up` now serves the Studio at `http://127.0.0.1:3217` on the machine it runs on, and nowhere else. To reach it from another machine, turn sign-in on (`REDDINGTON_AUTH_FILE`) and change the published address in `docker-compose.yml` yourself.
- **Credentials and redirects.** A credential profile's key is sent to the site the node names. If that site redirects to another one, the page is still fetched, without the key. A model provider, OAuth2 token endpoint or MCP server whose address redirects is reported as an error: set the address it redirects to.
- **Private addresses.** `allow_private_hosts` on an `http` node (and `REDDINGTON_ALLOW_LOCAL_WEB_EXTRACT=1` for `web_extract`) is now also needed for `100.64.0.0/10` addresses, which includes Tailscale.
- **Importing from n8n.** Keys written into an HTTP Request node are not converted. The report lists the node; attach a credential profile to it.
- **OAuth2 connections.** Ids that differ only in case or punctuation are refused. With sign-in on, the authorization-code flow now completes.

Still open after this part, and recorded in `docs/OPERATIONAL_PROTECTION.md`: the race between a sandboxed process and the server's file tools, attachments named by id in a workflow run, a credential profile used on a site other than its `base_url`, an MCP server installed from a preset being started at once, and the editor findings.

## Phase 65 fixes from the review of the whole codebase, part 3: the editor

`CHANGELOG.md` lists each fix. What changes for someone using the Studio:

- **Run input.** `••• → Run input` opens the JSON object that **Execute workflow** sends to the trigger. The same dialog holds the workflow JSON box: **Export JSON** fills it (and copies it), and a pasted bundle is imported with **Import this bundle**.
- **Leaving edits.** The Studio asks before another workflow replaces one with unsaved edits, and the browser asks before the tab is closed.
- **Node editor.** **Back to canvas** stores what was typed. If a field cannot be stored (for example JSON that does not parse), the editor stays open and the status line at the bottom says which field.
- **Hover buttons** on a node act on that node.
- **The `+` on a connection** opens its own small picker and inserts the node there.

Still open in the interface, recorded in `docs/RELEASE_READINESS.md`: panels of the older layout that the node editor hides and nothing else shows yet (profile goals, kanban and routines, the local agent panel, skill administration, the effect panel, the MCP catalog and preview), a chat thread redrawn while a reply is streaming, and uploads from a published app's page when sign-in is on.

## Phase 66 fixes from the review of the whole codebase, part 4: steps that did not get an answer say so

`CHANGELOG.md` lists each fix. What changes for someone using the Studio:

- **A model that fails, fails the step.** Agent, crew and compare steps no longer hand on an invented reply when their model is down. Use **Max retries**, **On error** or a fallback provider on the agent to decide what happens then, as for an LLM node.
- **`simulated: true`.** Two outputs are not the result of a real call, and say so in this field: an agent node whose provider cannot be called at all (the built-in `llama-local` provider when no local server is configured), and an MCP tool node bound to a built-in connector. A Condition on `simulated` can route them.
- **First run without a model.** The built-in templates that use an LLM or a crew need a provider that answers. Register one in **Model Providers** (Ollama, llama.cpp or any OpenAI-compatible endpoint) and pick it on the nodes; the preflight (**Check**) lists what is missing, including a disabled provider.
- **Agent trace.** A refused tool call shows `invoked: false`.

Still pretending, recorded in `docs/RELEASE_READINESS.md`: the side chat answers from a fixed template, `POST /api/agents/{profile}/{session}/turns` records the input instead of asking a model, the published OpenAI-compatible endpoint reports zero token usage, a loop in `parallel` mode over model steps runs them one after another, and the connector **Check** does not contact the server.

## Phase 67 fixes from the review of the whole codebase, part 5: the engine and its data

`CHANGELOG.md` lists each fix. What changes for someone running the Studio:

- **Webhooks, channels and published apps behind a public name.** Set `REDDINGTON_PUBLIC_HOSTS=hooks.example.com` (comma-separated, up to eight, no scheme, port or wildcard) on the server. Under those names only the routes made for outside callers answer: `/api/webhooks/...`, `/hooks/routines/...`, `/api/channels/{id}/inbound`, `/api/run/{slug}`, `/app/{slug}`, `/v1/chat/completions`, `/v1/models` and the OAuth callback. Each of them checks its caller by itself (a secret, a signature, a published key) or is public by what it is. The editor and the rest of the API keep answering `localhost` and `127.0.0.1` only. Put TLS in front (a reverse proxy or a tunnel); the Studio speaks plain HTTP.
- **`docker stop` is quick.** The server stops within about five seconds even with tabs open, and its workers' leases are released.
- **Slow scripts no longer freeze the Studio.** A code node, or a loop of code, runs beside everything else.
- **Loop templates** print an item as it is. To apply a variable, write the token in the template, not in the data.
- **Data table delete** needs a filter value. When the value comes from the input (`{{input.customer}}`) and the input has no such field, the step fails instead of deleting.

## Phase 68 fixes from the review of the whole codebase, part 6: real answers

`CHANGELOG.md` lists each fix. What changes for someone using the Studio:

- **Published workflows answer with the model's reply.** The answer of `/v1/chat/completions`, `/api/run/{slug}` and `/app/{slug}` is the last node's `reply`; failing that, its `transformed`, `text`, `content`, `output`, `message`, `result` or `context_text`; failing those, the node's whole output as JSON. Name a custom output field one of these when the workflow is published.
- **OpenAI clients can stream.** `stream: true` returns server-sent chunks. Since Phase 102 a workflow that ends in one model node sends its answer while the model writes it; any other workflow sends it in one content chunk when the run ends.
- **`usage`** on that endpoint counts the run's model calls. A workflow that calls no model reports zeros.
- **Connector Check** contacts the server. A stdio connector is started for the check, exactly as a workflow step would start it.
- **Loop mode `parallel`** with an LLM or router action sends up to four items at once. Use `sequential` for a provider that allows one request at a time.
- **Self-check** has a fifth line, `helper_scripts`.

## Phase 69 fixes from the review of the whole codebase, part 7: imports and switches

`CHANGELOG.md` lists each fix. What changes for someone using the Studio:

- **Importing a workspace bundle** is checked as a whole before anything is written. The error names the part that is wrong; fix the bundle and import again. This is a rehearsal, not one database transaction: a disk failure in the middle of the writing pass can still leave a partial import.
- **Variables** in a bundle update the workspace's variable with the same key, whatever its id.
- **The Filesystem MCP preset** needs a command with a folder, for example `npx -y @modelcontextprotocol/server-filesystem /srv/shared`. Do not expose the folder that holds the Reddington database.
- **CSV files** from tables and the audit log mark formula-looking cells with a leading apostrophe. A program that reads the CSV back sees that apostrophe; use the JSON export for machine use.
- **Eval runs** keep going when the tab is closed; reload the suite to see the result.
- **Rolling a skill back** does not switch it on or off.

## Phase 70 fixes from the review of the whole codebase, part 8: side chat and MCP presets

`CHANGELOG.md` lists each fix. What changes for someone using the Studio:

- **Side chat** needs a model provider that answers. Set the workspace's default provider to choose which; without one the first registered provider that answers is used, and the status line names it. With no provider, the question stays in the box and the reason is shown.
- **MCP stdio commands** may start with `NAME={env:NAME}` words and use `{env:NAME}` as arguments. The command keeps the variable's name; the value is read from the Reddington server's environment when the MCP server starts. Example: `SLACK_TEAM_ID={env:SLACK_TEAM_ID} npx -y @modelcontextprotocol/server-slack`.
- **Docker image**: rebuild it to get `pdftotext` (`poppler-utils`) for PDF text extraction.

## Phase 71 fixes from the review of the whole codebase, part 9: helpers, imports and the chat panel

`CHANGELOG.md` lists each fix. What changes for someone using the Studio:

- **Addresses**: `user:password@host` is refused when the workflow is saved; put the secret in a credential profile. An `@` in a path or query is fine.
- **Import a spec** (`POST /api/integrations/import-spec`): send `base_url` when the spec gives its server as a path or not at all and is pasted rather than downloaded.
- **Dead-letter queue**: a replay that takes longer than 16 s shows "still running"; the entry is marked replayed when the run succeeds.
- **Harness chat**: text may appear a word later than it is written, because the end of the text is held back while it could be the start of a secret.

## Phase 72 fixes from the review of the whole codebase, part 10: health, counts and checkpoints

`CHANGELOG.md` lists each fix. What changes for someone using the Studio:

- **System Health**: the Status row names what is wrong ("no worker is alive and 3 step(s) are waiting to run"), and the Providers row shows how many can be called. `GET /api/system/health` carries the same in `issues` and `providers.callable`.
- **Analytics**: per-provider calls and latency now include every candidate of every `compare` node, and skipped nodes are not counted. Numbers for the same history differ from before.
- **Checkpoint node**: it stores a cut and redacted copy of what the run carries, and at the limit of 512 checkpoints it replaces its own oldest one (`checkpoint_replaced`).
- **Publishing**: `POST /api/workflows?workspace_id=<unknown>` answers 404 and stores nothing.
- **Backups**: `reddington backup` works on a destination without hard links.

## Phase 73 fixes from the review of the whole codebase, part 11: outputs that did not fit

`CHANGELOG.md` lists each fix. What changes for someone using the Studio:

- **`truncated` and `truncated_fields`**: a `web_extract`, `http` or `media` step whose output would not fit the 64 KiB a step hands on now succeeds with the output cut, and these two fields name what was cut. Branch on `truncated` with a `condition` node when a cut output must not go on.
- **`web_extract`**: the form chosen in **Mode** is the one kept longest. To keep more of a long page, have the node ingest it into the knowledge base: the page is stored there at the size asked for in `max_chars`, before the output is cut.
- **`http`**: a text response longer than 32 KiB is cut; a JSON response longer than that fails the step with "the response is larger than the 32 KiB an HTTP step reads and is JSON, which cannot be cut". Ask the API for a smaller page.
- **`media`**: **Mode** decides what is kept when a file does not fit: the rows in `parse_table`, the text otherwise.
- **File Vault**: a table's rows are stored up to 128 KiB; a cell that reads as a credential, or a column named `token`, `secret`, `password`, `api_key` or `authorization`, is stored as `[redacted]`.

## Phase 74 fixes from the review of the whole codebase, part 12: prompts, preflight, model import and compute hosts

`CHANGELOG.md` lists each fix. What changes for someone using the Studio:

- **Prompt library**: a starter prompt you delete does not come back. Delete every prompt of a workspace and the starters are given again the next time the list is read.
- **Preflight**: the warning `provider_not_callable` names a node whose provider has no address to call. Give the provider a base URL in Model Providers, or choose another one.
- **Discover models**: a llama.cpp or Ollama server reached as `host.docker.internal` imports as a local OpenAI-compatible provider. The status line gives the reason for each model left out.
- **Compute hosts**: a foreground command may run longer than the host's idle allowance (up to the 300 seconds a command may take); the session's own time limit still ends it.

## Phase 75 fixes from the review of the whole codebase, part 13: sandbox allowance and slots

`CHANGELOG.md` lists each fix. What changes for someone using the Studio:

- **Agent sandboxes**: a sandbox holding something the server cannot read (folders nested too deep to open) shows as over its disk allowance; remove it under **Agent sandboxes** in the System Health panel.
- **A sandbox per run**: when 900 of the 1,000 slots are in use, the files of the runs that ended longest ago are removed before the idle time is up. Lower `REDDINGTON_SANDBOX_IDLE_HOURS` to keep fewer of them in the first place.

## Phase 76: webhook options

Four more fields on a trigger node whose type is **Webhook**, under the existing ones in its Parameters panel. Setting any of them saves the workflow as `schema_version` 30; a webhook that sets none is saved as before.

- **Callers sign in with**: the secret itself (as before: `X-Reddington-Secret` or `Authorization: Bearer`), **Basic** (the environment variable holds `user:password`; a caller that sends none is answered 401 with `WWW-Authenticate: Basic`), or **JWT** (a token signed with the variable's value, HS256). Basic and JWT need the **Secret environment variable** field filled. With JWT, what the token claims reaches the workflow as `webhook.jwt` (for example `{{webhook.jwt.sub}}`).
- **Allowed addresses**: addresses or CIDR ranges separated by commas (`203.0.113.7, 10.0.0.0/8`). Empty means any. A refused caller gets 403 and appears in the trigger's events as `address not allowed`. The address checked is that of the connection: behind a reverse proxy every caller has the proxy's address, so keep the list at the proxy instead.
- **Allowed browser origins**: the pages that may call the webhook from a browser (`https://app.example`), or `*` for any page. Empty means none: a page served elsewhere is refused, as before. Listing an origin lets that page fire the webhook from the browser of anyone who opens it, so pair it with a sign-in.
- **Hand the body on as the text sent**: the workflow receives the body unparsed under `body` and `webhook.body`. Use it when a signature must be checked over the exact bytes, or the body is a form or XML. The body is still limited to 64 KiB of text; a body that reads as carrying a credential is replaced by `[redacted]`.

The curl example under **Webhook URL** follows the sign-in chosen. For JWT it names a `$TOKEN_SIGNED_WITH_...` placeholder: the caller makes the token.

Converting an n8n export keeps a Webhook node's IP list, allowed origins and raw-body setting. Its Basic or JWT authentication is listed in the report: name the variable on the trigger and choose the sign-in.

## Phase 77: deactivate, duplicate, copy and paste a node

All four act on the node selected on the canvas, and each is also in the command palette (`Ctrl/Cmd+K`). The shortcuts work on the canvas (Editor and Split views), not while typing in a field or with the node editor open.

- **Deactivate** (`D`, the power button shown on a node, or **Deactivate** at the top of the node editor): the node stays in the workflow, drawn faded with an `OFF` badge, and a run skips it — the next node receives exactly what the deactivated node received. Use it to take a step out for a while without rewiring. Setting it saves the workflow as `schema_version` 31. A trigger, a condition, a switch and a join cannot be deactivated. **Execute step** and the run button on a node start a run of the workflow, so they skip a deactivated node too.
- **Duplicate** (`Ctrl/Cmd+D` or **Duplicate node** in the node editor): adds a copy named `<id>-copy` below the original, connected to the same node before it as a branch of its own. The original flow is not changed; drag connections to move the copy where it belongs. A copy does not keep "route failures to the error output", because its error output is not connected.
- **Copy** (`Ctrl/Cmd+C`) and **paste** (`Ctrl/Cmd+V`): the copied node is kept in this browser and pasted after the node selected at the time, in this workflow or in another one opened afterwards. A trigger or a join cannot be duplicated or copied.

Undo (`Ctrl/Cmd+Z`) takes back each of these.

In a run's timeline a skipped step is marked `deactivated`, and the run's events show `step.deactivated` for it. Preflight leaves a deactivated node's needs unchecked. A node deactivated in an n8n export stays deactivated when converted.

## Phase 78: schedules in a time zone, with names and shortcuts

A schedule is one of:

| Form | Example | Reads as |
| --- | --- | --- |
| Interval | `@every 15m`, `interval:60` | every 15 minutes; every 60 seconds |
| Cron line | `30 8 * * 1-5` | 08:30 UTC, Monday to Friday |
| Cron line with names | `0 9 1 JAN,JUL *`, `0 9 * * MON-FRI` | names for months and weekdays, any letter case |
| Shortcut | `@hourly`, `@daily` (`@midnight`), `@weekly`, `@monthly`, `@yearly` (`@annually`) | minute 0 of the hour; 00:00; Sunday 00:00; the 1st at 00:00; 1 January at 00:00 |
| In a time zone | `TZ=America/Sao_Paulo 0 9 * * MON-FRI` | 09:00 on São Paulo's clock, on its working days |

**Time zone.** Write it before a cron line or a shortcut, or type it into **Time zone of the cron line** in the trigger's fields (the editor writes it before the line for you). It is one of:

- a zone name of the system's time zone database, such as `America/Sao_Paulo` or `Europe/Lisbon`;
- a fixed offset, such as `-03:00` or `+0530`;
- `UTC`, which is also what a line without a zone uses.

Zone names are read from `/usr/share/zoneinfo` on the machine that runs Reddington. Where that database is not installed (a minimal container without `tzdata`), a zone name is refused when the workflow is saved, with the reason; a fixed offset always works. The provided Docker image installs `tzdata`. A zone file is read once per process: after the operating system updates its database, restart Reddington to pick the change up.

**When the clock changes** (daylight time):

- A time of day stays on the clock: `0 9 * * *` in `America/New_York` is 14:00 UTC in winter and 13:00 UTC in summer.
- A time the clock skips (02:30 on the night the clock goes from 02:00 to 03:00) runs once, at the moment of the change.
- A time the clock shows twice (01:30 on the night it goes back from 02:00 to 01:00) runs the first time only.
- A line whose hour or minute starts with `*` (`0 * * * *`, `*/20 1 * * *`) follows the hours that pass: it runs in every real hour, also in a repeated one, and not in a skipped one.

The day of the month and the weekday are the zone's too: `30 0 * * MON` at `+09:00` is Sunday 15:30 in UTC.

An interval takes no time zone. The preview of the next run stays in UTC and names the zone beside the line. Routines read schedules the same way. The n8n converter keeps the time zone of the n8n workflow's settings on converted cron lines where this system knows the zone, and says so in its report; otherwise the line is written in UTC with a note to check the hour.

## Phase 79: date operations in a time zone

The **UTC offset or time zone** field of the transform node's date operations (`date_now`, `date_format`, `date_add`, `date_extract`, `date_round`) takes, besides a fixed offset such as `-03:00`, a zone name of the system's time zone database such as `America/Sao_Paulo` — the same names, read the same way, as a schedule's time zone (Phase 78). In the workflow document it is still the `utc_offset` field.

With a zone name, the offset is the zone's at the date in question:

| Operation | In a zone |
| --- | --- |
| `date_now`, `date_format`, `date_extract` | the instant is read on the zone's clock: `2027-01-15T12:00:00Z` in `America/New_York` is `07:00 -05:00`, and `2027-07-15T12:00:00Z` is `08:00 -04:00` |
| `date_add` of seconds, minutes, hours | exactly that long; the result is written with the zone's offset at the new instant |
| `date_add` of days, weeks, months, years | the calendar date moves and the time of day stays on the zone's clock: 09:00 plus one day is 09:00, also across a change of clock (23 or 25 hours later) |
| `date_round` | the start of the hour, day, week, month or year on the zone's clock |

A time of day the zone's clock skips moves ahead by the skip (02:30 on the night the clock goes from 02:00 to 03:00 becomes 03:30). A time the clock shows twice stays on the side of the change it was reached from.

At Phase 79, `date_diff` counted in the start date's own offset; Phase 108 adds explicit named-zone calendar differences. A fixed offset reads exactly as it did. A zone name the system does not have is refused when the workflow is saved, with the reason. The n8n converter writes the n8n workflow's time zone into converted Date & Time steps where this system knows the zone.

## Phase 80: conditions with more comparisons and several tests

A `condition` node had four comparisons (`exists`, `eq`, `gt`, `lt`) and one test. In a workflow of schema 32 it has these, chosen in **Comparison** in the node editor:

| Comparison | `op` | Passes when |
| --- | --- | --- |
| Exists / Does not exist | `exists` / `missing` | the field is, or is not, in the payload (a field holding `null` exists) |
| Equals / Does not equal | `eq` / `ne` | the field is, or is not, exactly the value: null, a boolean, a text or a whole number |
| Greater than / At least / Less than / At most | `gt` / `gte` / `lt` / `lte` | the field is a whole number on that side of the value |
| Contains / Does not contain | `contains` / `not_contains` | a text holds the text, a list holds the item, or an object has the key |
| Starts with / Ends with | `starts_with` / `ends_with` | the field is a text that starts or ends with the text |
| Matches pattern | `matches` | the field is a text that fits a pattern where `*` is any run of characters and `?` any one. It is not a regular expression |
| Is empty / Is not empty | `empty` / `not_empty` | the field is missing, `null`, or a text, list or object with nothing in it (`false` and `0` are not empty) |
| All of several tests / Any of several tests | `all` / `any` | every one, or at least one, of 1 to 16 tests passes |

A comparison with a field that is not there does not pass, so its opposite does: `ne`, `not_contains`, `missing` and `empty` pass for a missing field.

**Several tests.** Choose **All of several tests** or **Any of several tests** and write the tests as a JSON list, each with `op`, `path` and, where the comparison takes one, `value`:

```json
[
  {"op": "eq", "path": ["order", "state"], "value": "paid"},
  {"op": "gte", "path": ["order", "total"], "value": 100},
  {"op": "contains", "path": ["order", "tags"], "value": "vip"}
]
```

A test is one comparison: a group inside a group is refused. To mix AND with OR, put one condition after another.

The first four comparisons, alone, are stored as before and need no new schema: workflows written earlier read and run unchanged. Choosing any other comparison in the editor moves the workflow to schema 32; a document of an older schema that holds one is refused with the version it needs.

**From n8n.** An If node with several tests joined by AND or OR becomes one `condition` with `all` or `any`, and its "starts with", "ends with", "is empty" and "is not empty" tests are converted. A test that reads an expression on the right-hand side, a regular expression, or a number with a fraction still leaves the whole node a placeholder, with the reason.

## Phase 81: an n8n Merge node becomes a join

The n8n converter used to keep every Merge node as a placeholder and drop the second connection into it, so a workflow whose branches met again arrived cut in two. A Merge node is now converted into a `join`:

- Each connected input of the Merge becomes one input of the join, named `input1`, `input2`, … after the Merge's input numbers, with the connection wired to it. Up to 8 inputs.
- The join waits until every branch into it has either produced or been skipped, and runs if at least one produced. This is what a Merge after the two outputs of an If does in n8n: the flow goes on whichever branch ran.
- Its output is **not** n8n's merged items. It is the list of what each input brought, in order:

```json
{"inputs": [
  {"port": "input1", "state": "produced", "value": {"order": 7, "paid": true}},
  {"port": "input2", "state": "skipped"}
]}
```

  Point the next step at the field it needs, for instance `{{input.inputs.0.value.order}}`. The report says so for every Merge it converts. The Merge's own mode (append, combine by key, choose branch) is not carried over.

What still cannot be a join, each said in the report:

- **Fewer than two connected inputs** (after the rules below): the Merge is kept as a pass-through `set` step and counted as a placeholder.
- **Two connections into the same input**: an input takes one; the second is dropped.
- **A connection that comes back from a node after the Merge** (a loop): dropped, because a workflow here has no cycles. Use a `loop` node.
- **Compare Datasets** stays a placeholder; `compare_lists` compares two lists of one payload.

## Phase 82: run up to a node

While building a workflow you want to see what one node produces without sending the email three nodes later. A run can now stop after a node:

- **In the editor.** **Execute step** in the node editor, the ▶ button that shows on a node, and **Run Up To Selected Node** in `Cmd/Ctrl+K` save the workflow and run it up to that node. The status line says `Run #N submitted, up to <node>: the nodes after it do not run.` **Execute workflow** still runs everything. This is a change: before Phase 82 **Execute step** and ▶ ran the whole workflow.
- **By API.** `POST /api/runs` takes `"stop_after": "<node id>"`. A node id that is not in the revision is refused with 400. With an idempotency key, the same key with another `stop_after` is refused with 409.
- **By CLI.** `reddington run --workflow <FILE|ID> --stop-after <NODE>`.

What runs and what does not:

- The node and every node that leads to it run as in any run: their permission mode, pins, retries and approvals apply, and a deactivated node on the way is still handed on.
- Every other step is settled without running its node. It hands on what it received, the way a deactivated node does, and is recorded with the event `step.not_run`. Nothing it would have written, sent or called happens: no HTTP request, no notification, no model call, no approval request, no wait.
- A `condition`, a `switch` or a `join` outside that part still decides, because it has no single thing to hand on; it changes nothing outside the run. The branch it does not take is skipped as usual. The same holds for the fixture preview node `mcp_pure`.
- The run ends `succeeded` when the node did. Its `output` is the output of that node only.

What the run says about it:

```json
{"id": 12, "state": "succeeded", "stop_after": "first",
 "output": {"first": {"order": 7, "stage": "first"}},
 "steps": [
   {"node_id": "first", "state": "succeeded", "output": {"order": 7, "stage": "first"}},
   {"node_id": "told", "state": "succeeded", "not_run": true, "output": {"order": 7, "stage": "first"}}
 ]}
```

`stop_after` and `not_run` are left out of a run that ran everything, so the view of every other run is unchanged. The timeline carries the same `not_run` flag; node telemetry and the canvas show these nodes as `skipped`, and the live canvas does not mark them green.

A replay (`POST /api/runs/{id}/replay`) stops after the same node. So does a replay from the dead-letter queue, whole or from the failed node; it uses the workflow as it is now, and is refused with 409 and the reason when that node is no longer in it.

Only a run started through `POST /api/runs`, the CLI or a replay can stop after a node. Webhooks, schedules, published apps, channels, routines and subworkflows always run everything.

## Phase 83: date functions of expressions in a time zone

`{{$now}}` and the date functions of a template token worked in UTC only, so "today" or "09:00" in a message was the UTC day and hour. Two additions, both in the **Date** group of the expression picker:

| Function | Example | Result |
| --- | --- | --- |
| `date_in: "zone"` | `{{input.created \| date_in: "America/Sao_Paulo"}}` | the same moment on that zone's clock: `2026-03-09T11:05:00-03:00` for `2026-03-09T14:05:00Z` |
| `date_add: amount, "unit", "zone"` | `{{input.due \| date_add: 1, "day", "America/New_York"}}` | the date moved on that zone's clock |

- The zone is an offset (`-03:00`) or a zone name of the system's time zone database (`America/Sao_Paulo`), as in the date operations of the transform node.
- What follows `date_in` keeps that clock: `{{$now | date_in: "America/Sao_Paulo" | date: "yyyy-MM-dd"}}` is today's date in São Paulo, which between 21:00 and midnight there is not the UTC date `{{$today}}` gives.
- `date_add` with a zone follows the rule of the transform node: seconds, minutes and hours are exactly that long; a day or more keeps the time of day on the zone's clock, also across a change of clock (so one day can be 23 or 25 hours).
- A zone the machine does not know is not guessed: the function does not apply and the token stays in the text as written, like any function that does not apply.

`{{$now}}` and `{{$today}}` themselves are unchanged and stay in UTC. There is no setting that moves every expression of a workflow to a zone; the zone is written where it is wanted.

The n8n converter writes `date_in` with the zone of the n8n workflow's settings after every `$now` it converts (`{{ $now.toFormat('HH:mm') }}` becomes `{{$now | date_in: "America/Sao_Paulo" | date: "HH:mm"}}`), where this system knows the zone, and reports it. Without a zone it knows, `$now` stays in UTC and the report says so, as before.

## Phase 84: n8n AI nodes are converted

The n8n converter kept every AI node as a placeholder, and the model, tool and memory nodes connected under it arrived as loose steps in the flow. Now:

- An **AI Agent**, a **Basic LLM Chain** and OpenAI's **message a model** node become an `llm` node. Other AI nodes (retrieval chains, vector stores, summarization, image and audio operations) stay placeholders, and the report says so.
- **The prompt** is the text written on the node, with its expressions converted like any other field. A node that takes its prompt from the chat gets `{{input.prompt}}` when the workflow starts with a chat trigger, because a chat thread and a published app send the message as `prompt` here; otherwise the field n8n itself would read (`chatInput`, or `input` / `chat_input` for older versions of the chain).
- **The system message** (the agent's, the chain's system messages, the `system` messages of the OpenAI node) is written at the start of the prompt. Assistant and extra user messages are left out and reported.
- **The reply** is written where n8n wrote it, so the steps after it still find it: `output` for the agent, `text` for the chain, `content` for the OpenAI node (n8n: `message.content`).
- **What was connected under the node** is read with it and has no step of its own; the report lists these nodes under `attached`.
  - *Model*: its model name picks the provider. If a provider here that is switched on serves that same model id, it is written. Otherwise the built-in `llama-local` is written as a place-holder and the report says to pick the provider on the node.
  - *Tools*: an `llm` node calls no tools. The report names them; use an `agent` node whose profile has them.
  - *Memory*: not carried over. A chat thread keeps its own history; a `memory` node stores values.
- **A provider can be chosen for all AI nodes**: the select **AI nodes: …** in **Explorer → Integrations → Convert an n8n workflow**, or `"model_provider_id"` in `POST /api/integrations/n8n/convert`. A provider that does not exist is refused with 400.
- A **Chat Trigger** becomes a manual trigger, with a note on how to chat with the workflow.

A prompt this converter cannot read (JavaScript in the expression), an empty one, or one longer than 4,096 characters with its system message leaves the node a placeholder, with the reason. A key pasted into a prompt is not written into the workflow. Model options (temperature, maximum tokens) are not carried over: they belong to the provider here. The workflow is imported in plan mode, as before.


## Phase 85: workflow preflight refuses ACP providers

An enabled ACP provider is valid for direct harness chat, but is not callable by a workflow model node. Preflight now returns a failed check with code `provider_acp_unsupported` and the affected node ID. A disabled provider still returns `provider_disabled`; a deactivated workflow node is excluded. Defaults and rules of a router nested inside a loop are now included in the provider references, just like standalone routers.

This is a static check: it does not establish network availability or change direct harness chat, the workflow schema or SQLite. See `src/workflow_preflight.rs` and `tests/studio_phase85_preflight_acp_smoke.py`.

The full Phase 0 workflow can also validate pushes to `claude/phase-*` branches before a PR is opened; it checks out the push SHA (or the PR head SHA for PR events). The existing PR checks and merge gate are unchanged.

## Phase 86: continue a stopped workflow checkpoint

Previously `teleport` with `resume: true` queued the root of the workflow again: even notifications or other external actions before the checkpoint were repeated. Teleport now prepares handoff metadata only; this request returns 409 without creating a new checkpoint or run.

To continue locally, execute up to an actual **Save checkpoint** node in a single active linear workflow. After the source succeeds, open the shared **Explorer → Checkpoints** from canvas or chat, choose **Resume**, and confirm the remaining steps may have side effects. The API is `POST /api/checkpoints/{id}/resume?workspace_id=…`. It validates the source run, original step output and workspace, restores the completed prefix atomically in a new queued run pinned to the original revision, and uses the normal permission gates for the remaining steps. The request is idempotent per checkpoint (202 new, 200 reused). The run has `resume_after` and a source `replay_of`; restored steps have `restored: true`, `not_run: true`, zero attempts and skipped telemetry. No old approval, lease or model spending record is copied.

Only an engine-created checkpoint whose run explicitly stopped at that node is accepted. A run that already executed downstream, a branch/join, a deactivated node, imported or manual checkpoint, teleport child, or configured run limits is refused. Cumulative budgets and complex frontiers require further design. The restored data comes from the verified original local run, not editable or redacted exported snapshots; secret-shaped values are refused. The original run is untouched. Direct replay and DLQ replay of the continuation are refused rather than rerunning the saved prefix. No harness transfer or provider substitution is claimed.

Implementation: `src/workflow_checkpoint_resume.rs`, `src/sqlite.rs`, `src/session_api.rs`. Tests: `tests/studio_phase86_checkpoint_resume_smoke.py`, the unit test of the supported topology, and the browser audit's real click and confirmation from the Chat explorer (`tests/e2e/release_audit.cjs`).

## Phase 87: truthful routine memory summaries

Routine history (in the shared Explorer from canvas or chat) used to say `memory updated` for a read, search, or even an arbitrary leaf payload with memory-shaped fields. The terminal-run summary now examines the pinned workflow revision and completed memory steps that actually ran. Reads and searches report `memory read`; confirmed writes and successful deletions of an existing entry report `memory updated`. Planned, pinned, disabled, and restored steps are excluded. A failed step with an uncertain effect is not proof of a mutation, and this is not an exhaustive record of agent tools or subworkflows. Existing recorded summaries are not rewritten.

The authenticated v2 `mcp_pure` preview was reviewed (H-P1): the fixture-only capability is explicitly the intention of ADR 0006 and the UI labels it as a fixture. General MCP connector execution remains the separate `mcp_tool` path. No approval gate was broadened. Implementation: `src/workspace_routines.rs`; smoke: `tests/studio_phase87_routine_memory_smoke.py`. No workflow or SQLite schema changes.

## Phase 88: image header evidence before vision payloads

File Vault previously marked every declared image as `vision_ready: true`, even plain text named PNG. The metadata now reports a MIME-matching recognized raster header with positive dimensions for PNG, JPEG, GIF and WebP (`image_validation: header_only`), an unrecognized header, or an older unchecked row. A header match is not full image decoding and does not prove a particular model accepts the bytes.

Vision Payload mode rejects a non-image or mismatched/unrecognized header. It only produces a vision block for a recognized raster image; other modes can still report file metadata and documents, with no false vision block. The shared vault-to-model path checks bytes before sending each image in direct chat or a workflow, adding an explicit text notice instead of sending an unrecognized attachment. Old metadata is not trusted; actual bytes are checked on use. Files remain in the vault, and normal download is unchanged. The editor badges distinguish checked and unverified headers without a layout redesign.

Implementation: `src/workspace_files.rs`, `src/workflow_media.rs`, `web/media-studio.js`. Tests: raster header unit test and `tests/studio_phase88_vision_readiness_smoke.py` (synthetic local model). No schema change, no full decoder, no real model-provider verification.

## Phase 89: prevalidate package table creation

The package import formerly rehearsed its workspace bundle but only deserialized data-table columns in a dry run. Apply wrote the workflow bundle before table creation checked names, descriptions, column definitions and capacity. A valid preview could therefore precede a deterministic late failure and partial install. The importer now plans the table creations first, with the same definition checks as direct table creation, rejecting duplicate package names, malformed table lists and aggregate capacity beyond 64 tables before any workflow writes. Dry-run returns the plan's created/skipped counts; apply uses that same plan. Existing tables retain their existing schema and rows, so ignored definitions for those tables are not reapplied. The entire package import is still not one transaction: external concurrent changes and storage failures after validation remain possible.

Implementation: `src/studio_packages.rs`, `src/workspace_tables.rs`; tests: unit plan test and `tests/studio_phase89_package_tables_smoke.py`. No schema or dependency change. The shared package import surface in Explorer remains unchanged.

## Phase 90: live research templates

The gallery's **Web Research & Digest Agent** and **Web Research → Data Table CRM** now require a URL in the run input (`{"url":"https://example.com/page"}`) and a configured runnable model in the router's provider chain. The built-in default remains `llama-local`; select your configured provider in the inspector if needed. The reader no longer has fixed inline HTML, and the router no longer has a pinned answer. The digest actually ingests the fetched page into knowledge; CRM upserts the fetched URL, title and model reply. The in-app notification is explicitly a dry-run preview, not a delivered message. Saved workflows and intentional user pins or inline HTML are not rewritten. The ordinary web extraction network policy is unchanged.

The smoke `tests/studio_phase90_live_research_templates_smoke.py` serves two different pages and a stand-in OpenAI-compatible model on loopback, using the existing explicit local-extraction opt-in for the test only. It checks the actual request and model prompt, knowledge ingestion and distinct CRM rows. No external service was called. Implementation: `src/workflow_web_extract.rs` and `src/workflow_data_table.rs`. No schema, migration, dependency or UI change.

## Phase 91: credential configuration checks, not vendor authentication

The existing `POST /api/credentials/{id}/test` checks environment-variable presence and the base URL's host policy. It does not send a request or authenticate with a vendor, because there is no portable safe authentication endpoint for arbitrary credential profiles. The response now explicitly includes `check_scope: configuration_only` and `remote_verified: false`. For compatibility, `ok` and `ready` retain their environment-presence meaning. `base_url_status: ssrf_blocked` is a distinct warning, and the existing UI action is called **Check configuration**; it no longer says the credential itself is ready. The masked header preview is unchanged. Actual verification remains an explicit integration operation against a known service with authorized credentials. The local smoke checks configured, missing and blocked profiles, masked values and absence of a call to a local fixture. Implementation: `src/credential_profiles.rs`, `web/credential-profiles.js`; no schema change.

## Phase 92: nonmutating cache and table inspector previews

The cache and data table inspector previews run the actual SQL operation under a short immediate SQLite transaction and roll back its effects, including when validation returns an error. The response is labelled `test_mode: preview` and UI says no changes are saved. Hypothetical IDs, hit counts and stored/deleted rows are previews, not persisted objects. The preview does not apply to external effects or media-file uploads. These two test routes previously applied operations by default; callers intentionally using a test route to write data must now explicitly send `apply: true` (response `test_mode: apply`). Normal workflow runs, CLI, table CRUD and explicit cache actions do not change. The test routes remain authenticated and workspace-scoped. No schema change.

Implementation: `src/node_preview.rs`, `src/workflow_cache.rs`, `src/workflow_data_table.rs`, existing inspector modules. A Rust test proves rollback on both success and error, and `tests/studio_phase92_node_previews_smoke.py` checks cache set, hits and invalidation plus table auto-creation, upsert and delete against the actual server. Previous smokes that deliberately wrote data through test routes request explicit apply.

## Phase 93: inline media extraction without saving a file

An inline `POST /api/nodes/media/test` containing `content_base64` used to upload into File Vault before generating its test output. It now validates the workspace, file name and size, extracts and redacts the supplied bytes, and returns `preview_only: true` and `planned: true`, with `file_id: null` and no attachment. A recognized image produces a metadata-only `image_preview` with dimensions and no download URL. No knowledge document is written even if auto-ingest is selected. A caller that needs a reusable file identity must explicitly upload to the vault; testing an existing file by id still works. Extraction runs outside the shared store lock; at most two inline extraction requests run at once (others receive 409). Existing workflow media execution and the upload UI are unchanged. File decoding and full model vision verification are not claimed; PDF extraction may use its existing temporary-file helper but leaves no permanent vault file.

Implementation: `src/workspace_files.rs`, `src/workflow_media.rs`, `src/workflow_media_api.rs`. Rust test checks the image preview's lack of reusable identity. The hosted smoke `tests/studio_phase93_inline_media_preview_smoke.py` checks text, CSV, recognized and invalid image headers, no vault file or knowledge document, and unchanged explicit upload. No schema or dependency change.

## Phase 94: multiple node selection and movement

Shift/Ctrl/Cmd-click selects or deselects individual nodes while keeping one primary node for its inspector. Select All Nodes is available in the command palette, or Ctrl/Cmd+A with canvas focus. Drag any selected node, or use Alt-arrow on a selected node, to move the selection by one common bounded delta. Escape returns to the primary node; single click selects one. Selection is local to the open editor, not a document field. Undo/redo retains the normal workflow snapshots. Individual actions still require one node; there is no rectangle selection, group copy/paste, group delete or conversion to a sub-workflow.

Implementation: `web/editor.js`, `web/n8n-shell.js`; the existing position fields remain compatible with older workflow schemas. `tests/studio_phase94_multi_selection_smoke.py` and `tests/e2e/phase94_multi_selection.cjs` drive real Chromium pointer and keyboard events and verify the saved layout and unchanged edges. Rust compatibility test in `src/workflow_groups.rs` uses schema 3.

## Phase 95: fence uncertain GPU rental creation

When a create call may have succeeded but no usable instance id is known, the rental is `unconfirmed`; do not retry creation or mark it failed at zero. The provider stays blocked for rent/edit/delete even across restart. Its declared-price estimate is at least the saved approved maximum before destroy is requested, not the actual bill or an external spending cap. Explicit refusal HTTP 400/401/402/403/404/405/422 or a local request construction error is still considered a definite refusal; other non-2xx responses, transport errors and missing ids are uncertain. An authenticated owner (or local owner when auth is disabled) checks the provider console, removes the instance if needed, and explicitly attests the exact label via `POST /api/compute/rentals/{id}/reconcile`; the result is `reconciled`, not `destroyed`. Actor/time and cost estimate remain in the row. The API never asserts the provider confirmed this manual reconciliation.

Implementation: `src/compute_rental.rs`, `src/compute_rental_api.rs`, `web/integrations-hub.js`. SQLite migration 66 adds the states and reserve/attestation fields; historical failed rows are preserved, not reclassified. `tests/studio_phase95_gpu_reconciliation_smoke.py` uses a stand-in that simulates creating an instance without giving an id; tests restart, fencing, explicit owner attestation, role restrictions and missing id on 200. No real GPU or vendor account exercised.

## Phase 96: native agent calculator

Enable `calculator` in an agent node's tool allow-list, or in its profile. The model may call it with `{"expression":"2 + 4 * (3 - 1)"}`. It returns `{"value":10.0,"numeric_type":"binary64"}`. The grammar supports decimal literals, parentheses, unary signs, addition, subtraction, multiplication, division and remainder; no functions, identifiers, exponent notation, scripts or network access. Limits: 512 ASCII bytes, nesting at most 16, finite binary64 values; divide-by-zero is an error, and values are not exact decimal arithmetic. Uses the existing tool permission and iteration gates. A chat thread linked to such a workflow can use the same tool; direct model chat is not changed.

Implementation: `src/agent_calculator.rs`, `src/agent_tools.rs`, `src/agent_runtime.rs`. Unit grammar tests check precedence and rejection; `tests/studio_phase96_agent_calculator_smoke.py` checks actual tool traces and chat workflow execution with a local model stand-in. No paid provider or real external service is called.

## Phase 97: import a calculator-equipped AI Agent

The converter recognizes the n8n AI Agent's enabled `@n8n/n8n-nodes-langchain.toolCalculator` connected through `ai_tool` and creates an `agent` node with `allowed_tools: ["calculator"]`. It preserves the Phase 84 provider choice, converted prompt and `output` field. The native tool uses the bounded binary64 decimal grammar from Phase 96, not the entire n8n Calculator language. Disabled, malformed or differently typed calculators do not grant tools; other tools and memory remain pending items in the report. Without a recognized calculator, Phase 84's `llm` mapping remains. Import stays in plan mode until explicitly changed. Linked chat uses the executed revision's explicit model or agent output field when no standard reply key exists, rather than falling back to the user's prompt.

Evidence: `src/n8n_convert_ai.rs` unit tests and `tests/studio_phase97_n8n_calculator_agent_smoke.py` exercise the converter, native calculator trace, downstream expression and linked workflow chat against a local stand-in. No n8n code was copied; node type and connection format follow the publicly documented Calculator sub-node at https://docs.n8n.io/integrations/builtin/cluster-nodes/sub-nodes/n8n-nodes-langchain.toolcalculator/. Not tested against a live n8n instance or paid model.

## Phase 98: pinned routine permission conflicts

If a workspace routine names a revision and its non-plan workflow-level permission mode differs from that immutable revision's mode, manual, scheduled and webhook admission now refuses before submitting any run. The history contains a `blocked` item with the two modes, revision and no run id; manual and webhook callers get 409. Scheduled occurrences advance their existing schedule cursor before making the check, so a blocked slot is not retried indefinitely. Select a matching revision or change the routine's mode. Plan-only routines still produce their read-only preview, matching routines use the selected revision unchanged.

This is a guard against the previously ignored setting, not a per-run permission overlay. Unpinned routines retain their existing republish behavior; existing per-node overrides and child workflow modes are unaffected. `src/workspace_routines.rs` unit and `tests/studio_phase98_pinned_routine_permissions_smoke.py` verify mismatch, blocked history, no side effects, matching revision and plan mode. No schema change.

## Phase 99: actual agent profile route resolution

`POST /api/agent-profiles/{id}/resolve` keeps the old top-level profile fields and adds a `resolution` result. A read-only, never-published profile-default probe uses `resolve_agent_route`, the same selector used by workflow nodes. It reports the selected primary and fallback, classification, locality and permission, and notes disabled or unresolved routes, missing model endpoints, absent credential environment values, or ACP being unsupported by workflow-agent dispatch. `remote_verified: false` is always present: no model, harness, remote authentication or network request is made. Node-level overrides, ancestor depth and run-specific context are not part of this profile-default check.

Persisted profiles in the shared Agents Explorer now have **Check route**, accessible in both Canvas and Chat. An enabled profile is labelled unverified before the check. The legacy deterministic and delegation entries are not treated as profiles. Unit tests compare resolution against the real workflow selector; `tests/studio_phase99_profile_route_resolution_smoke.py` checks disabled, fallback, missing secret configuration and zero requests at a local stand-in; the Chromium audit exercises the shared control in both views.

## Phase 105: arithmetic between input fields

Binary arithmetic functions in existing tokens can now take an unquoted numeric input reference, such as `{{input.price | times: input.quantity | round: 2}}` or `{{input.a | plus: input.rows.0.amount}}`. Only `plus`, `minus`, `times`, `divided_by` and `modulo` accept this argument. Its path is limited to the current scoped input, with the same nested and list-index lookup as the main token. It must resolve to a JSON number; strings are not coerced. A missing field, wrong kind, invalid arithmetic or unknown function leaves the entire token unresolved, as before. Quoted arguments remain literals. No variable-reference arguments, generalized expression evaluator, JavaScript, conditionals or new n8n syntax translation were added.

`src/expression_filters.rs` uses typed literal/reference arguments and resolves numeric references once through the existing `src/workspace_vars.rs` renderer. `tests/studio_phase105_numeric_expression_references_smoke.py` checks preview, unresolved and redaction cases, two workflow runs, loop-scoped input and linked chat. Catalog size and schema stay unchanged.

## Phase 106: explicit skill activation history

The existing registry is shared by Canvas and Chat. The enable and disable endpoints now use the authenticated operator's identity and append a version with note `enabled` or `disabled` in the same SQLite transaction as the activation change. Repeating a request for the current state does not create a new version or touch the timestamp. A failed history insert rolls back the activation change. Version rollback continues to restore the content only, preserving the current activation state. Existing history is not backfilled; the separate create, edit and rollback snapshot paths have not been made atomic by this phase.

Evidence: `src/agent_memory.rs`, `src/skill_registry.rs`, `src/skill_registry_api.rs`, `tests/durable/phase38.rs` and `tests/studio_phase106_skill_toggle_history_smoke.py` (including injected history-write failure and restart). No schema or dependency change; no external service.

## Phase 107: bounded grouped evaluation patterns

An evaluation case can specify `"assertions": {"regex":"^(red|blue)+$", "regex_dialect":"grouped"}`. Omitted dialect or `legacy` retains the previous literal interpretation of groups and alternation; saved cases are not rewritten. The grouped mode supports parentheses, alternatives, anchors, character classes, dot, the ASCII shortcuts `\\d`, `\\w`, `\\s` outside classes, escaped punctuation and line escapes, and `?`, `*`, `+` on atoms or groups. Empty alternatives, counted repetitions, lookaround, backreferences, flags and unsupported escapes are refused. Matching is still a search unless anchored. Both dialects use a bounded NFA with one state set per input position, not recursive backtracking. Patterns are limited to 256 bytes, grouped nesting to 16 levels, input to 32,768 Unicode scalar values and matching work to four million units. Exhaustion yields a failed assertion with an explicit incomplete reason, never a completed nonmatch. The shared evaluation case JSON editor identifies the opt-in. No schema or dependency change.

Evidence: `src/eval_suites.rs`, `src/eval_grouped_regex.rs`, unit compatibility and bounded-work tests, and `tests/studio_phase107_eval_regex_dialects_smoke.py` (API validation, real evaluation against a local model stand-in, persisted results). No full PCRE, JavaScript regex or real model-account verification is claimed.

## Phase 108: date differences on a named zone's calendar

The Date & Time transform's `date_diff` now exposes the existing `utc_offset` field in the inspector. For months and years with an explicit zone, both instants are read on that zone's clock and a complete calendar step is checked with the same `datetime::add_in` rule as date addition. For example, 2026-03-07 at 10:00 in New York to 2026-04-07 at 10:00 there is one month, even though the UTC offset changes. Negative differences also count complete steps; month-end clamping and skipped/repeated clock times follow the existing calendar addition rules. Seconds, minutes, hours, days (24 hours) and weeks remain elapsed durations. With no supplied zone or a fixed offset, the previous behavior is unchanged. A previously hand-written `date_diff` with a named zone now uses that zone's actual calendar instead of its initial fixed offset. The n8n converter carries a known workflow zone for month/year differences but leaves elapsed-unit differences unchanged.

Evidence: `src/datetime.rs`, `src/workflow_transform.rs`, `src/n8n_convert.rs`, `web/editor.js`, Rust tests and `tests/studio_phase108_calendar_diff_zones_smoke.py` (forward and reverse DST boundary, short interval, fixed and absent zone, linked chat and conversion). No additional dependency, schema version or migration.

## Phase 109: drag expression tokens into node fields

The existing Map Data popover supports native drag-and-drop for path, variable and clock tokens. The token text, never the preview value, is inserted at the current selection in the original field or appended to a different visible registered field. The ordinary click-to-insert and function controls are unchanged. A drop requires a drag created by the picker for the current workflow, selected node and workspace; stale asynchronous catalog and preview results are ignored. No parser, runtime, workflow schema or SQLite migration was needed. Whole-node output previews now use the same value mask as leaf previews, closing a bypass of the existing secret-shape detector. Linked chat runs use the same saved workflow templates.

Evidence: `web/expression-picker.js`, `web/style.css`, `src/studio_expressions.rs` (unit regression for the whole-node and leaf previews), `tests/studio_phase109_drag_mapping_smoke.py` and `tests/e2e/phase109_drag_mapping.cjs` (native Chromium drag, foreign data, click alternative, save and real execution). No drag mapping from the separate node input pane or table view; function buttons still use clicks and external text retains browser behavior.

## Phase 110: portable SKILL.md interchange

The Skills section of Explorer accepts a UTF-8 Markdown file up to 12 KiB. Review parses the document without writing; confirmation imports a new, disabled registry skill, and the existing enable/edit actions remain separate. Content edits through the Studio use `PUT /api/studio-skills/{id}/content` (same update shape, activation ignored), preserving activation and recording the edit atomically; the old PUT route is unchanged for existing clients. The same registry is available to visual workflow agents and their linked chat sessions. Import and first version history write together in a transaction, including the capacity check; duplicate names conflict rather than overwrite. Export downloads only portable instructions, not activation, routing class, tags, tool IDs, display name or version history. The API is `POST /api/studio-skills/markdown/import` (default preview, `commit: true` for import) and `GET /api/studio-skills/{id}/markdown`. Only a portable lowercase identifier and nonempty description in plain or JSON-quoted scalar front matter are understood, followed by the Markdown body. CRLF is normalized to LF. No external resources or commands are loaded; unknown fields and YAML constructs are refused. Existing secret-material and size checks apply. No new dependencies or migrations.

Evidence: `src/skill_markdown.rs`, `src/skill_registry.rs`, `src/skill_registry_api.rs`, `web/visual-explorer.js`, Rust unit tests, and `tests/studio_phase110_skill_markdown_smoke.py` (preview/no write, forced history failure, duplicate/invalid/secret rejection, export roundtrip, workflow agent and linked chat with a model stand-in, restart). Not a general YAML parser or full Agent Skills directory importer.

## Phase 111: honest agent tool-loop endings

The tool loop now returns a typed stop rather than canned success for an iteration/time limit, an empty final answer or a failed follow-up model request. Follow-up model requests are bounded by the remaining loop deadline. A run-budget refusal retains its original failure code; other incomplete loops settle as `stopped` with an explicit reason and no automatic retry (including a node with its own retry policy), so the runtime does not silently repeat external actions already requested. Explicit workflow error routing remains unchanged. The step is settled under its claim lease before attempted tool history and a terminal error trace are recorded, best effort in the existing trace store. No final-answer output is fabricated. Linked chat shows the run failure via the existing run-backed reply logic. Initial model-dispatch failures and explicit simulation remain as before. No schema or dependency change.

Evidence: `src/agent_runtime.rs`, `src/main.rs`, `src/run_agent_steps.rs`, unit tests, updated bounded-loop expectation in `tests/studio_phase38_hermes_agent_smoke.py`, and `tests/studio_phase111_agent_loop_failure_smoke.py` (real worker with model stand-in: tool mutation followed by failure, bounded spin, explicit retry policy, successful loop and failed linked chat). This is not rollback of external tool effects or exactly-once completion; a manual replay can repeat effects, and a trace write can fail after settlement.

## Phase 112: attempt-local agent task list

Two native tools in the existing agent allow-list, `todo_list` and `todo_write`, let the model read or atomically replace a list of up to 12 tasks. Each has a unique validated id, a bounded single-line title and a state of pending, in progress or completed; at most one task is in progress. The usual tool permission gate applies. Validation failures keep the earlier list, including duplicate ids or secret-shaped fields. A fresh invocation of the agent loop begins empty (including another run, retry, node or linked workflow chat turn). Tool receipts carry `source: agent_reported`; completion is not proof that anything ran. The existing native tool catalog and workflow inspector expose the tools without a new UI surface. No filesystem or network actions, database migration or new dependency.

Evidence: `src/agent_todo.rs`, `src/agent_tools.rs`, `src/agent_runtime.rs`, unit tests and `tests/studio_phase112_agent_todo_smoke.py` (model stand-in: read, write, invalid replacement, read intact, update and final answer on two executions and linked chat). No persistent task manager, swarm, context compression or slash command is claimed.

## Phase 113 — Independent Git projects for ACP threads

The optional `repository` object in an operator's `REDDINGTON_HARNESSES` entry has exactly two fields: `bundle` (absolute local Git bundle file) and `commit` (40 lowercase hexadecimal SHA-1 characters). For example, the operator creates a bundle from an approved local checkout with `git bundle create /srv/approved/project.bundle HEAD` and reads the commit using `git rev-parse HEAD`. No HTTP route takes these fields, credentials, commands, or paths. The bundle must be content-reviewed and readable by the sandbox UID, outside the sandbox's private temporary mount points; its canonical path and every ancestor must be root-owned and not group/world writable. It is intentionally shared as a read-only seed; it must not contain other users' private code or secrets.

A thread with this setting requires user or namespace isolation, even if the general harness minimum is `none`. On first use, the supervisor records a preparing row linked to the sandbox in SQLite. A child under the sandbox UID, with an empty inherited environment, disabled system/global Git config and hooks, local file protocol only and no recursive submodules, initializes an independent repository in `project`, fetches the bundle HEAD, checks that it is the exact approved commit, and creates `reddington-chat-<thread suffix>`. No remote is configured; the temporary fetch metadata is removed. The setup is bounded by 60 seconds, can be cancelled with the turn, and is checked against the sandbox's disk allowance before opening ACP. It is not a kernel disk quota or memory cgroup.

On later turns the supervisor does not run Git over the harness-controlled repository. It checks the directory and its independent .git directory and ownership, then starts the harness with the project cwd (including session/new and session/load); HOME is still the sandbox root. It never resets commits or edits. A mismatched seed, failed setup, missing directory, or symlink refuses the turn and requires explicit sandbox removal. Removing a Git sandbox cascades its preparation row and clears the obsolete ACP session id; the next turn prepares it anew. The Studio reports the branch created at preparation and preparation state, not the harness's current checked-out branch. It does not expose the configured bundle path in normal API metadata.

Validation target: Rust seed, thread id and migration tests, and a root smoke using real local Git and a fake ACP peer across two sessions, restart, bad commit, malformed cwd and reset. No external account, provider, real harness, remote Git sync, arbitrary setup/teardown scripts, shared worktree, or new network service. The pinned Hermes route and its isolation gate are unchanged; ACP providers remain unavailable to workflows/arena/compare/crew. This is a partial Cloudroom capability, not full parity.

## Phase 114 — Reserve ACP turns before admitting messages

The prior path checked the in-memory busy flag, read the thread and inserted its user message in separate database calls, then acquired the harness turn inside the spawned stream. Two concurrent sends could therefore both enter the transcript before the losing stream was refused. The regular thread PATCH also did not check the active harness turn.

Admission now reads the thread and ACP provider snapshot, reserves the thread, and inserts the user message within one store-lock operation. The reservation is carried through the assistant/error persistence; the actual ACP dispatcher cannot claim a thread late or turn a previously admitted ordinary model request into an ACP turn. Non-streaming ACP guidance remains compatible. Thread updates, deletion and harness mode changes check the active reservation under the same store lock. The background stream uses the caller's audit context. Sandbox files and removal of chat sandboxes use the same reservation; a stale janitor observation is refused if the row changed. No lock is held across the model call except the existing per-sandbox lock and the lightweight in-memory reservation.

A simultaneous send which loses the reservation receives HTTP 409 before writing a user row. Editing a thread or changing permissions during its ACP turn is refused, including while waiting for a permission card. The reservation lasts until reply persistence, not until a slow subscriber drains SSE. This is not a durable prompt queue or exactly-once delivery: the browser disconnect still ends the harness turn under the existing policy. Durable event replay, background execution and prompt queueing are subsequent work. No workflow schema or SQLite version change. The real harness and Hermes isolation gates remain unqualified.

Validation target: Rust exclusivity test for turn/maintenance reservations, static contract, and a new smoke racing two actual HTTP stream requests against a stand-in ACP peer, checking one admitted message, HTTP 409 for competing mutations, denial of the pending tool request and a subsequent successful turn. No real harness account or paid resource.

## Phase 115 — Durable ACP turn receipts and interrupted-attempt recovery

A real streaming ACP request with an enabled provider now creates a running receipt in the transaction that inserts the user's message and derives its initial title. The receipt is keyed by that user message, with a per-thread unique active index. It stores identifiers, provider, state and timestamps only, not a duplicate prompt, reply, command, token or ACP resume identifier. Non-streaming guidance and other model/workflow calls do not create receipts.

A completed or stopped harness stores its scrubbed reply and terminal receipt in one transaction. Cancellation without text and setup errors settle without inventing an assistant message; protocol failure is recorded as failed rather than completed. If storage cannot settle a running receipt, the active index fails closed until recovery. One Studio HTTP server per canonical local database owns an OS-locked sidecar (`.studio-harness.lock`); a second Studio fails closed even if it uses a different port. Separate workers and headless commands do not take this authority. On Studio startup after binding the listener (not when a separate worker or command opens SQLite), a running receipt is marked interrupted and its ambiguous ACP resume identifier is cleared. No old permission is delivered and no turn is automatically replayed. Thread/message deletion and existing chat retention also remove the associated receipts through foreign keys.

The existing thread harness state returns its most recent receipt as `last_turn`; the existing Harness field identifies an interrupted attempt. SQLite user_version 68; no new workflow schema or dependencies. The transport is still tied to its browser stream: durable token/event history, reconnection to a running turn and detached execution are NOT delivered by this phase. Nor is survival of an external process across restart, cross-machine migration or the Hermes isolation gate claimed.

Validation target: Rust transaction and fence tests, contract checks, and a server smoke with a fake ACP peer that kills the server while a permission is pending, verifies that a second server cannot recover the live receipt, then verifies interrupted receipt and stale-permission refusal at restart, starts a new session, exercises successful and cancelled terminal receipts and deletion. No external account or paid resources.

### Phase 116 — ACP turns that outlive the browser

A streaming chat request can opt into `background: true` only for an enabled
ACP provider. The Studio uses this option for harness threads; ordinary model
and workflow streams, and ACP clients that omit it, retain their previous
disconnect behaviour. The turn holds its thread reservation and the original
login authority while it runs. The server checks revocation/expiry during the
turn and refuses new permission answers once that authority is revoked.
Explicit stream cancellation remains available. The harness state returns
`background_stream` and current pending permission cards to an authorized
Studio caller. After reload the UI polls that state, offers the pending cards
and Stop, and loads the stored transcript when the turn settles. The Phase 115
receipt still records process interruption rather than automatically launching
a replacement. No live replay or historical token/thought recovery, queue,
steering, restart continuation, real harness account or new service. Tested
with a stand-in ACP peer on the real Studio server, disconnecting the client
while permission is pending, approving through another request, stopping and
revoking the original login. No schema, migration or dependency change.

## Phase 117 — Bounded replay of active ACP events

Opted-in background ACP turns expose a bounded in-memory event window at
`GET /api/chat/sessions/{id}/harness/events?stream_id=…&after=0`. The caller must
have ordinary Studio chat read access and the matching still-authorized turn;
the stream ID is a fence, not authentication. Each retained event has a
sequence; `next` is the high-water cursor and `gap` explicitly reports a missing
prefix. A cursor ahead of the turn is invalid, another stream or ended turn
is not found. Only 64 simultaneous windows are allocated, each at most 128
serialized events and 64 KiB of accounted event bytes (not a process memory
limit). If no window can be allocated, background execution remains available
and its status reports replay unavailable. Source events are the same scrubbed
events sent to the existing SSE client. No event contents are written to SQLite
or telemetry. A reconnected Studio polls the window, renders a bounded live
text preview, shows gaps, and continues to use current permission cards and
the final transcript rather than replayed permissions. Window data disappears
when the reservation ends (including server restart). No terminal history
replay, native harness journal, queue, new dependency or schema change.
The real-server smoke uses a stand-in ACP peer to test a reconnect, monotonic
cursor, expired and wrong-turn refusal, eviction and settled transcript.

## Phase 118 — FIFO of explicit ACP follow-up prompts

While an opted-in background ACP turn or its queue is active, an editor or
owner can submit a text-only follow-up at
`POST /api/chat/sessions/{id}/harness/queue` with `{ "content": "..." }`.
The request returns 202 with a queue ID, not a chat message or completed run.
A single driver per thread admits prompts in order through the ordinary
streamed ACP admission and durable receipt transaction. No ordinary send can
overtake pending prompts; permission-mode changes, thread changes/deletion
and chat sandbox maintenance are fenced until the queue is empty.
The original login and audit actor remain attached to an item; expiry or
revocation removes it before launch. Provider/harness identity and permission
mode are checked again; an unsuccessful admission is reported, never retried
automatically. An editor may cancel their own waiting items, an owner any
waiting item; an item already being admitted must be stopped through its turn.
The queue supports up to eight pending prompts of 8 KiB per thread, 64 thread
queues, and eight recent admission/cancellation/failure records per queue;
idle queues may be evicted. Queue text and authority live only in process
memory, with no new persisted secrets, automatic replay, restart survival,
attachment support, editing, reordering or steering. The Studio offers
Queue prompt next to Stop and shows pending items and cancellation outcomes.
An admitted item is not proof of successful execution; its ordinary turn
receipt and transcript remain authoritative. No schema or dependency change.
The real-server smoke exercises FIFO, actual user/reply rows, cancelled and
revoked prompts, competing direct send and mode change, and queue cleanup
against the stand-in ACP peer, not a real provider account.

## Phase 119 — Edit and reorder waiting ACP prompts

The queue item route accepts `PATCH` with exactly one of
`{ "content": "new text" }` or `{ "move": "up" }` / `{ "move": "down" }`.
Text is checked by the same bounded prompt validator as enqueue. Only the
original actor with a still-active original login may edit the prompt; an
owner cannot change a prompt that will execute under someone else's
authority. An editor can swap adjacent waiting items belonging to that editor;
an owner can reorder any waiting items. No one may change or move an item
being admitted, displace another item that is being admitted, or move beyond
the queue ends. The existing lock serializes updates with the driver's claim,
so a changed item is not admitted under a stale copy. Provider, origin,
permission mode and creation IDs are unchanged. The queue exposes per-item
capability flags used by the chat's edit and move controls. The real-server
smoke proves the changed order and text in the actual admitted messages
and refuses cross-actor edits and unfair editor moves. Only a stand-in ACP
peer, not a real harness account; no persistence, steering, schema or dependency
change.

## Phase 120 — bounded terminal ACP event metadata

When an opted-in detached ACP turn settles, its available Phase 117 window is projected to sequence and event type plus boolean session-resume or permission decision. No raw token chunks, thought text, tool data, IDs, permission options or transport/login credentials are stored. The ordinary scrubbed assistant reply remains the textual transcript. Archive, terminal receipt and assistant message (if any) share a transaction. A failed storage attempt never becomes a successful reply.

The thread harness state lists `archive_ids`. Authenticated operators can read `GET /api/chat/sessions/{id}/harness/turns/{user}/events`; the user-message ID must belong to that thread. The chat message expands read-only recorded event metadata; prior permissions never become actionable. The response has `next`, `gap` and `events`. Oldest windows are evicted beyond 1024; each archive is capped at 128 events and 64 KiB; deleting a thread cascades its windows. SQLite user_version 69, no workflow schema or dependency change.

This is not a native harness journal, full text event replay, live crash recovery, restart continuation or teleport. It only records the suffix available when a turn settles; no provider account, external service or real ACP harness was exercised. Unit tests and `tests/studio_phase120_harness_archive_smoke.py` exercise the SQLite bounds, privacy projection, receipt ownership, cancellation and restart of the Studio with a local stand-in.

## Phase 121 — ACP negotiation and protocol write deadlines

The operator's `turn_seconds` is a wall-clock ceiling for the ACP process from spawn, including negotiation (maximum 60 seconds, also bounded by the remaining turn). Every JSON-RPC frame write is capped at the smaller of two seconds and the remaining deadline; cancellation retains its bounded two-second grace. If a write fails or may have emitted a partial frame, the transport is poisoned and the ambiguous ACP resume ID cleared. The process/group is terminated using the existing cleanup path, a failed turn is recorded, and the thread can run a new attempt. This does not include Git preparation before process spawn; it is not a token/cost quota, resource isolation proof or the separate Hermes gate.

Rust unit tests cover the write deadline calculation. `tests/studio_phase121_harness_deadline_smoke.py` uses a deliberately stalled ACP subprocess (negotiation and a small full pipe) and verifies the failure, process cleanup and successful fresh turn in the same thread. No native harness accounts or paid services are needed. No schema, dependency or UI change.

## Phase 122 — reviewed ACP context compaction

An idle thread with an enabled ACP provider and no queued prompts can apply a manually written or locally drafted context briefing. The `POST /api/chat/sessions/{id}/harness/compact/preview` endpoint takes an explicitly chosen enabled callable local provider with zero configured input/output cost; it makes one real model call outside the database lock, returns a draft and its exact message anchor, and does not apply it. It refuses inputs beyond 256 new messages or 32 KiB and does not silently truncate a draft. A review can also be written manually, without any model call. The local designation and configured cost are not a verification of the operator's external billing arrangements.

`POST /api/chat/sessions/{id}/harness/compact` takes `through_message_id` and `summary` (up to 4,000 UTF-8 bytes), rejects stale previews, secret-shaped text and running/queued turns, persists the summary and clears the native resume ID in one transaction. The original messages, receipt history, permission mode, sandbox and Git project remain unchanged. On a fresh ACP session, the summary replaces the covered transcript in context; newer messages keep up to 4,000 trailing bytes and the active user's message is excluded by its receipt. The chat conversation exposes a secondary “Compact context” panel with explicit review and confirmation. SQLite user_version 70; workflow schema and dependencies unchanged.

This is text briefing for a new session, not native harness context compaction, automatic compaction, process teleport, deletion or in-place rewind. Unit/contract tests and `tests/studio_phase122_harness_compaction_smoke.py` exercise the local model call, stale fence, actual new session context, transcript preservation and deletion after restart with local stand-ins only.

## Phase 123 — fence ACP prompts to the original provider configuration

The process-local waiting queue holds the exact configured non-secret model provider snapshot (including revision, creation and configuration identity, model tier/classification and locality) alongside the original login and mode. Admission rejects a revised, removed or replaced provider, even when its ID and harness name are unchanged. No message or receipt is inserted for that refused item. The queue records a safe explicit failure reason and continues with later independently accepted prompts whose configurations still match. The old turn, already actually admitted, is not retroactively replaced. No secret values are retained and nothing is persisted in SQLite for the queue.

Rust tests verify the snapshot fence. `tests/studio_phase123_queue_provider_fence_smoke.py` updates a provider's classification during an active fake ACP turn, verifies that the old waiting prompt is refused and a new explicitly queued prompt actually runs. No schema, dependency, real harness account or paid service change. The queue is still process-local and not restart-durable.

## Phase 124 — recover waiting ACP prompts without replaying authority

Waiting prompts now have bounded SQLite recovery drafts (eight per thread, 512 total across all threads, including inert recovered drafts). Their text, original actor, mode, order and fingerprint of the non-secret provider registry snapshot are retained, never the login token or authority. Cancelling and editing/reordering live prompts also updates their draft. Startup recovery occurs under the Studio authority lock and marks surviving entries as inert. No harness process or pending prompt is automatically relaunched.

The chat lists recovered drafts separately. Only their original actor, authenticated again with editor or owner access, may use “Requeue at end”; this appends to the current live queue, not ahead of other live prompts. An owner can inspect/discard but cannot execute someone else's draft. An unchanged provider configuration and permission mode are required; if changed, discard and submit a fresh request. A new ordinary turn can run while recovered drafts await explicit reauthorization. Hidden drafts still count against capacity. An admission transaction consumes the corresponding draft, inserts the user message and starts its durable turn receipt together; a crash before commit preserves the draft and one after commit leaves only the receipt. Storage failures never cause automatic admission retry; if a durable row survives a storage error, restart Studio to inspect it. Thread deletion cascades to the drafts.

SQLite user_version 71. Workflow schema and dependencies unchanged. The smoke uses a real Studio and fake ACP, kills Studio with SIGKILL twice, verifies inert ordered drafts, original-account authorization, atomic consumption, receipt interruption, absence of duplicate messages and deletion. This does not resume a native harness process, restore a login, guarantee delivery across external tool side effects, or qualify the real Hermes isolation gate.

## Phase 125 — cumulative ACP protocol-time allowance

With `REDDINGTON_HARNESS_THREAD_SECONDS` set to a whole number from 10 to 604800, a chat thread can reserve no more than that many ACP protocol seconds in total. Unset by default. Every known ACP admission from this phase records the full granted allowance even when the cap is unset, so enabling or lowering it later uses that accumulated count. Previous phases have no historical reservations. The grant is the lower of the configured harness turn duration and remaining allowance; less than ten seconds remaining refuses admission before any user message, receipt or queue transfer is committed. A remaining ten seconds grants a ten-second timeout instead of the larger configured one. The original definition's program, arguments, Git seed, model classification and location do not change. The grant is carried on the in-memory turn reservation only after the database write and is used by the existing protocol deadline/CPU-time path; no default fallback can launch a known ACP turn without a valid grant.

The count is conservative: it reserves the entire grant, never refunds unused time, and remains charged across cancellation, failed launches and server crashes. It bounds the sum of authorized protocol deadlines, not measured wall-clock time including Git preparation, scheduler delays, cancellation grace and process cleanup; it is not cgroup isolation, a billable cost or model-token counter. Queue entries compete for the remaining allowance at admission, and a rejected draft is not converted into a user message. The Studio shows the current count, cap and next grant in the chat and disables new sends when exhausted, while Stop stays available. Thread deletion removes the count; another independent thread has its own allowance, so this is not an instance-wide quota. No real harness service was contacted. Hermes's pinned route and isolation gate remain unchanged.

SQLite user_version 72; no workflow schema or new dependency. The Rust test checks atomic rollback, separate threads and persistent bounds. The real Studio/fake ACP smoke restarts after consuming the first grant, proves the next actual protocol deadline is shortened and a subsequent send is refused, and verifies that two waiting prompts cannot both consume the final grant.

## Phase 126 — isolate and report run-time watchdog failures

The existing one-second run-time watchdog used to abort an entire pass when reading a single revision or settling a single overdue run failed. It also discarded the resulting error at the caller. The sweep now evaluates each open run independently, keeps checking the others when one revision cannot be read, and attempts the remaining overdue settlements even if one fails. A run is counted as stopped only after the same existing terminal transaction commits; an ancillary refresh error cannot undo a committed stop.

The latest completed sweep's failed-check count appears in `protection.run_time_watch_unresolved` and degrades `/api/system/health` while nonzero. `protection.counters.run_time_watch_failures` is cumulative for the process; a successful subsequent sweep clears the current health issue but not this counter. A total sweep error contributes one incomplete check rather than pretending all runs were evaluated. The process logs a bounded, generic diagnostic on first failure, every 60 consecutive failures and recovery, without revision contents, run identifiers or raw errors. These are process-local watchdog diagnostics, not proof that an external worker's own watchdog is healthy or that an unresponsive watchdog can be detected. The existing deadline, terminal failure code and cancellation logic are unchanged.

A Rust test and real Studio smoke deliberately corrupt a revision in a disposable test database, show that another overdue run is still settled, and restore the document to demonstrate recovery of the degraded health state. This addresses a confirmed failure-isolation weakness; it does not claim to explain or fix the intermittent older Phase 103 separate-worker timing failure. No workflow or SQLite schema change, no dependency.

### Phase 127 — Explicit ACP child threads

A person can create an empty child from a root ACP thread using **New child** in the thread actions or `POST /api/chat/sessions/{id}/harness/children` with a title and an enabled operator-defined ACP provider ID. `GET` lists at most eight children with title, provider, live running flag and last persisted turn outcome; the **Children** action reads this status on demand. The relationship uses the existing parent field with no fork message, while normal transcript forks are unchanged. A child inherits only the workspace, never the transcript, persona, permission mode, native session, queue, sandbox, Git files or budget. It starts in manual mode on the first explicitly sent prompt. A child has its own per-thread time reservation; this does not impose an aggregate parent budget. Nested child creation is refused. No lifecycle cascade is added. No automatic delegation, scheduling, parent notification or shared output is claimed. Existing graph-based crews and subworkflows remain unchanged. Tests use fake ACP only, including a Playwright check of the actual child creation, parent navigation and status listing controls. The smoke also verifies authenticated viewer read-only access, unauthenticated refusal and explicit editor creation.

### Phase 128 — Literal conditional expression

`{{input.decision | if_equal: "yes", "accepted", "other"}}` compares the current scalar with the first literal using exact JSON equality (no string/number coercion), returning the second or third literal. A missing path is represented by null as in other template functions. Lists/objects, field references in the arguments and secret-shaped arguments are refused. The result can be passed to later functions; strings remain subject to the existing output bound. The catalog exposes the function in Map Data without a separate editor implementation. The same renderer serves preview, transform nodes and workflow-linked chat. No JavaScript, arbitrary code, schema or database migration. The server smoke exercises both branches, rejected forms, preview, graph and chat.

### Phase 129 — Secret-shape checks throughout expression evaluation

Expressions now refuse credential-shaped literal arguments, object keys, and every intermediate result before another function can rewrite it. This uses the existing conservative shape detector, not a credential classifier or vault. A secret-shaped expression token is marked unresolved and rendered as a mask; preview also masks token labels, not only the final text. A token that forms a secret-shaped result from separate fragments is left unresolved like other invalid expressions. Preview and workflow-linked chat use the same renderer as workflow nodes. No schema, dependency or migration. This does not retroactively remove stored workflow documents or inputs containing literal credentials, establish detection of every secret type, or replace secret management.

### Phase 130 — Reject credential-shaped literals in new workflow expressions

The common SQLite revision-write path validates new workflow documents before opening the transaction. It inspects expression tokens in nested strings and keys for the same conservative credential-shape detector as Phase 129. An invalid new revision or update is refused without echoing the token; older stored documents are not rewritten or revalidated by this write-only guard. Bundle imports already have a wider secret hygiene check. Plain text outside expression tokens, literal credentials outside that scope, and raw execution inputs remain out of scope. No change to the workflow schema, SQLite version, dependencies, or the Hermes/PostgreSQL gates. The smoke checks absence of the rejected revision and verifies an accepted revision still runs in graph and linked chat.

### Phase 131 — Protect private session paths from symbolic aliases

The shared agent file-tool resolver refuses the private session directory after canonicalizing the deepest existing path, as well as checking its lexical name. Direct links, chains of links, and writes creating a new file beneath a linked private directory are refused. Ordinary aliases within the workspace remain supported. The unit test checks read, list and write; the Studio smoke creates a separate run sandbox and checks the same boundary through a shared agent workflow and linked chat. This is a path-resolution correction, not a defense against concurrent symlink replacement, hard links or arbitrary shell commands; no change to the isolation gates, schemas or dependencies.

### Phase 132 — Check resolved paths against sandbox ownership

On sandboxes with a dedicated Unix UID, file access checks both the lexical chain and the canonical chain of the deepest existing path. Foreign-owned components, multiply linked regular files, unresolvable links and paths beyond the sandbox directory are refused. Missing descendants remain writable only when their existing ancestors are owned by the sandbox. Ordinary links whose targets and ancestors all belong to the sandbox still work. The root-only Studio smoke injects operator-owned files and a directory plus a multiply linked file into a disposable run sandbox, and exercises the rejection and permitted alias through the graph and linked chat. This is not an atomic check-and-open defense against races; the shared-folder and level-none policies are unchanged. No schema or dependency change.

### Phase 133 — Literal file search for native agents

Allow-list `fs_search` in the agent node or profile. The catalog exposes its read effect and arguments through the existing picker. It accepts a relative text-file path and a non-empty, case-sensitive single-line literal of up to 256 bytes; the UTF-8 file is limited to 256 KiB and the result contains up to 100 one-based matching line numbers plus a truncation flag. No snippets, regular expressions, recursive traversal, shell commands or index are returned or used. The same runtime path and permission gates as the other file tools apply, including the fixes in Phases 131–132. The smoke checks the catalog, literal matching, matches beyond the read tool's preview, truncation, denied paths and graph/linked chat execution. No new schema or dependency.

### Phase 134 — Exact literal file patch for native agents

Allow-list `fs_patch` as a write tool, with a relative existing UTF-8 file and distinct literal `old` and `new` strings. The old text must occur exactly once, including overlapping occurrences; the input and resulting file cannot exceed 256 KiB. An absent or ambiguous match, credential-shaped text, multiply linked file or special-mode file is refused before writing. The tool uses a same-directory exclusively created temporary file, preserves regular permissions and (on Unix) ownership, checks for observed concurrent content changes, and replaces the file by rename. It returns only its path, the resulting byte count and one replacement. This is not a unified-diff parser, a transactional compare-and-swap against other filesystem writers, or a promise to preserve ACLs and extended attributes. The usual workspace and sandbox gates still apply. The smoke tests exact, ambiguous, absent and credential-shaped patches in graph and linked chat, as an ordinary user and as root with an isolated UID. No schema or dependency change.

### Phase 135 — Cache template data is not reinterpreted

Cache-specific direct `trigger.` aliases (including the existing webhook-body fallback) are resolved through `workspace_vars::interpolate_with` in the same pass as all other template tokens. Previously the substitution was pasted into a new template and parsed again; data resembling an expression could unexpectedly read another field. Returned data is now emitted literally. Existing mode semantics, TTL, schemas and dependencies are unchanged; function-bearing tokens still use the common renderer. The regression checks the inspector's rollback preview, a graph cache set/get and the same path in linked workflow chat. Existing cache rows are not rewritten.

### Phase 136 — Cache credential-shaped values and legacy responses

A set whose value template resolves empty copies its input; the resulting serialized value is now checked as well as the rendered template and key. The same conservative credential-shape check refuses resolved get/invalidate keys and live cached values with credential-shaped contents before a hit count is recorded. Historical rows are not rewritten or deleted automatically: list/delete responses mask credential-shaped values, and credential-shaped keys and their hashes, so an operator can remove the row by ID or clear its namespace. The regression generates a synthetic credential fixture, verifies no cache write from the fallback input, then injects legacy rows into a disposable database and checks graph, chat and API refusals without exposing the fixture. This is scoped to cache rows and cache responses, not a purge of historical database pages, raw workflow inputs or other stores. No schema or dependency change.

### Phase 137 — Explicit dispatch to selected ACP children

An editor can select 1–8 existing independent ACP children of the same root, enter one prompt, and confirm the dispatch in the existing thread menu. The API checks the entire selection before dispatch and rechecks membership, operator-configured enabled providers, active authority, per-thread admission, existing permissions and budgets before each independent background turn. The response identifies which turns were admitted and which were not; a busy or queued child is not silently retried. A started receipt is not a successful result. Children keep separate sessions, modes, histories and scratch directories. The API smoke uses the fake harness; browser coverage exercises actual selection and confirmation. No shared context, automated delegation, parent notification, aggregate budget, automatic retries or ACP graph execution is provided. No schema or migration change.

### Phase 138 — Bounded and scoped directory listings and file reads

The file-tool listing visits at most the first 1,000 directory entries, filters paths through the existing workspace isolation and (for a dedicated UID) ownership checks, and returns at most 200 accessible entries sorted by name. A scan or result bound sets `truncated`; a truncated list is not a complete or globally sorted directory inventory. Private session directories and symbolic aliases to inaccessible paths are omitted; ordinary internal aliases remain visible. The file reader checks the opened regular file and reads at most 256 KiB plus one byte to detect growth. These checks do not promise atomic protection from concurrent path replacement. Unit tests exercise the scan cap, shared and root-run smokes exercise actual graph and linked chat file-tool scopes. No new schema or dependencies.

### Phase 139 — Native file writes and append bounds

The native text write tool refuses observed non-regular, multiply linked and special-mode files. It opens without truncating, checks the opened file, and only then writes or truncates for replacement. Append requires bounded valid UTF-8 existing content, checks the final combined size (256 KiB), and checks the combined text for credential-shaped material, including a prefix and suffix that arrived in separate calls. Normal replacement of an oversized regular file remains possible. The result reports bytes written by that call, not total size. The checks are not atomic against other filesystem writers and are not a universal secret detector or a kernel disk quota. Rust tests and graph/linked-chat regression cover rejected oversized and split-credential appends and a hard-link alias. No schema or dependency change.

### Phase 140 — Local file bounds for SSH compute transfers

Native agent `compute_push` checks the regular opened local file and reads at most 64 MiB plus one byte to detect growth after either metadata check. Both directions refuse observed non-regular, multiply linked or special-mode local files; incoming bytes are bounded before a parent directory or file is created, and replacement checks an open file before truncating it. Normal binary data remains supported. The existing session, SSH host-key and permission checks remain in place. Unit tests exercise the bounded reader; graph and linked-chat smoke uses a real local loopback `sshd`, temporary host keys and a mock model, verifying rejected oversized/hard-link transfers and an exact binary round trip. This is not a kernel quota, remote filesystem isolation, concurrent-path-race solution, real GPU test or real rental-provider test. No schema or dependency changes.

### Phase 141 — Credential-shaped object keys in redacted outputs

The shared JSON redactors remove credential-shaped object keys together with their values, recursively, instead of returning the original key with a redacted value. A non-colliding `[redacted-key]` marker records that one or more entries were removed; ordinary keys and the existing behavior for credential-named fields remain. The HTTP header redactor applies the same rule. Native agent tool results are redacted before the transcript size clip, and existing invocation-argument redaction uses the fixed shared function. Unit tests cover nested keys and marker collisions; a real Studio graph and linked chat use local HTTP and model stand-ins to exercise HTTP JSON replies and agent tool arguments/next prompts. This is scoped to these redaction paths, not a universal detector or purge of raw historical data. No schema or dependency change.

### Phase 142 — Delete selected ordinary linear chains

With multiple canvas nodes selected, Delete (while the canvas has focus) or the existing command palette action **Delete Selected Linear Nodes** checks the whole selection before asking for confirmation. Only ordinary nodes with exactly one input and at most one output are eligible; root/trigger, condition, switch, join and pure MCP preview are protected. The editor contracts each selected linear chain, preserving its entry source port and exit destination port, refusing to leave a routing output without a destination. It preserves unrelated edge order, records a single undo entry, and edits only the unsaved document; it does not rewrite expression references or delete server-side history. Confirmation, cancellation, protected root, undo and save are exercised with real browser events. The saved graph is also executed directly and through linked workflow chat. This is not arbitrary group deletion, group copy or group-to-subworkflow. No new schema or dependency.

### Phase 143 — Native workflow-linked session title search

The opt-in `session_search` native read tool takes a nonempty literal title query (up to 120 bytes) and a result limit of 1–20, default 5. The store derives the workflow and workspace from the executing run, not from model arguments, and searches the latest 500 threads linked to that exact workflow and workspace, using SQLite's `lower` + `instr` (ASCII case-insensitive; `%` and `_` are literal). It returns only session id, title and last update time, not message content, provider details or other threads. Unknown scope arguments are refused; no automatic enabling. The store test includes a cross-workspace linked row, and the real graph and linked-chat regression excludes other workflows and direct-model sessions. No schema or dependency change; no ACP workflow execution or cross-session context transfer.

### Phase 144 — Keep workflow chat links in their workspace

New and updated chat links, and forks, must match the linked workflow's workspace. Both the ordinary and streaming message admission paths refuse a historical mismatched workflow link before inserting the user message; the submit paths check again under the store lock in case the workflow was reassigned between admission and submission. Historical links are not changed automatically: an operator may clear or replace the link with a valid one. Existing direct-model threads without a workflow link are unaffected. Tests exercise a valid graph and linked chat, cross-workspace create/update/fork refusal, and a deliberately mismatched historical row with no new message or run. This is a link-consistency guard, not workspace-scoped member roles. No schema or dependency change.

### Phase 145 — Bind routines to workflows in their own workspace

Routine creation, update and plan reject a workflow in a different workspace. Existing records that no longer match are not silently modified or run: manual, scheduled and webhook execution record a blocked history item with no run id; scheduled occurrences still advance their cursor once. The check takes place before published permission-mode changes and run submission. Valid routine execution and linked workflow chat remain unchanged. This complements Phase 98's pinned permission-mode guard, but does not introduce a per-run permission overlay or workspace-scoped instance member roles. No schema or dependency change. The store test exercises a mismatched scheduled occurrence; the HTTP smoke checks manual, webhook, plan and create/update refusal against a deliberately mismatched stored row.

### Phase 146 — Accept restricted quoted and block descriptions in SKILL.md

The existing text-only importer accepts single-quoted scalars (doubled quotes escape an apostrophe) and a simple two-space-indented description block using `|`, `|-`, `>` or `>-`. Only nonblank, uniformly indented lines are allowed: literal joins with newlines, folded joins with spaces, and the dash omits the final newline. Nested or blank paragraphs, tabs, other block indicators, unknown fields and tool grants are still rejected. Document and field size limits and secret checks still apply. The export format remains JSON-quoted text and round-trips the parsed description; import still defaults to preview and creates a disabled skill only on explicit commit. The smoke activates the reviewed skill and actually reads it from a visual workflow agent and linked chat with the local model stand-in. This is not full YAML or richer skill metadata; no schema or dependency change.

### Phase 147 — Cache expressions use the executing run

Runtime cache set/get/get-or-pass/invalidate interpolation now uses the same run-and-pinned-revision scope as ordinary workflow expressions. The earlier implementation called the editor preview scope, which may include a different run's outputs, including a later node's output from a previous run. The original input is still forwarded without adding scope fields; workspace variables, inspector previews, TTL and mode semantics are unchanged. The Rust test runs a cache step before a later node twice, and the server smoke executes the same workflow twice directly and once in linked chat, checking actual current trigger/upstream values and absence of the earlier output in stored cache keys and values. Missing ordinary dotted tokens retain their existing unresolved literal behaviour. Historical entries are not rewritten. No schema or dependency change.

### Phase 148 — Run-local HTTP and web extraction preparation

Worker HTTP and web_extract preparation now uses the same pinned-revision, run-local expression scope as ordinary workflow execution rather than the editor preview's historical fallback. This covers templated URLs, query values, headers, bodies, multipart fields and inline HTML. The web extraction settlement reuses the actual prepared request sent to the helper instead of interpolating it a second time after the response. Explicit preview preparation, SSRF guards, workspace selection, credential handling and other HTTP semantics remain unchanged. The Rust store test forces a completed older run and checks that both preparations ignore its later node output while preview still sees it. The real Studio smoke executes the graph twice and via linked chat, checks the captured request at a local HTTP stand-in and verifies the inline extractor output. No internet destination or real account was used; no schema or dependency change.

### Phase 149 — Isolate router and crew prompts by run

The worker calls run-scoped preparation for router prompts and crew tasks. Workspace variables and the pinned workflow revision are read as before, but the runtime no longer uses the preview fallback to other runs. Explicit editor previews still use their existing scope. The crew trace receives the actual task prepared before model calls rather than rebuilding the task during settlement. The shared Rust regression checks a real old run and a new run with a later node that has not executed. The server smoke uses a local model stand-in to capture actual router and two member requests for two graph runs and linked chat. This phase does not change provider selection, permissions or the agent/compare preparation paths; no schema or dependency change.

### Phase 156-R — Agent and compare templates render only configured text in the executing run

Agent and compare workers now use run-local template preparation, with workspace variables and pinned revision, instead of the editor preview's historical fallback. Profile instructions, node instructions, skill instructions and configured prompt templates render once. Values read from the step's prompt path, the input prompt and the fallback JSON are kept as literal data. A compare agent candidate receives the already rendered comparison prompt as literal text, rather than scanning it again. Existing raw assembly and interpolated size bounds are retained; agent prompts are checked for credential-shaped material before and after rendering. Explicit preview methods still use the preview scope for their configured templates; literal input is intentionally no longer interpreted there either. The store regression checks provider and agent candidates with an earlier completed run and a prompt containing a template-shaped value; the real graph and linked chat smoke use a local OpenAI-compatible stand-in to verify the actual prompt text delivered. This does not alter permission modes, provider selection or the tool loop. No schema or dependency change.

### Phase 157-R — Data-table expressions use the executing run

Actual table claims use only node outputs from their own run when rendering record templates and query/count/delete filters, including a delete's key-field fallback and auto-create seed. The input forwarded to subsequent nodes remains unmodified by the expression scope. Explicit editor tests retain their prior behavior, including preview rollback; no saved rows or documents are rewritten. The regression runs two graph executions and a linked workflow chat against the real SQLite store, confirming that a future node's previous output cannot affect the records or query count. Implementation: `src/workflow_data_table.rs`; smoke: `tests/studio_phase157_data_table_run_scope_smoke.py`. No schema, migration, dependency or UI change.

### Phase 158-R — Direct LLM prompts separate configuration from received data

The claimed LLM node renders only the configured prompt and published skill instructions, using the executing run's expression scope. Received prompt-path text and appended multimodal data are not interpreted as new templates; configured expression results are likewise not rescanned. The raw 8 KiB and final 16 KiB runtime prompt ceilings remain. Non-claim preparation retains its existing behavior. The graph and linked workflow chat smoke captures requests against a local stand-in model and checks that a future node's previous output and template-like data never enter the prompt by secondary expansion. Implementation: `src/workflow_model.rs`, `src/main.rs`; smoke: `tests/studio_phase158_llm_run_scope_smoke.py`. No schema, migration, dependency or UI change.

### Phase 159-R — Knowledge ingest preserves received text as data

The knowledge ingest node no longer interprets template delimiters in the content received from earlier steps when `content_template` is absent. This applies to the actual write and to a node in plan mode. Explicitly configured content templates retain their existing one-pass interpolation and content redaction/chunking is unchanged. The graph and linked workflow chat smoke checks two writes and a no-write preview per run, and retrieves the actual stored documents. Implementation: `src/workflow_knowledge.rs`; smoke: `tests/studio_phase159_knowledge_literal_content_smoke.py`. No schema, migration, dependency or UI change.

### Phase 160-R — Permission smoke waits for the worker gate by elapsed time

A Phase 134 CI attempt failed while the run was still progressing: its start step was leased and the model step was waiting. The existing permission smoke made 40 HTTP requests with no delay, which was not a stable bound on worker scheduling. The test now waits against a monotonic 10-second polling deadline, sleeping 25 ms between checks, still requires the actual `awaiting_approval` state, and fails immediately for terminal runs. Unit tests simulate a gate appearing after more than 40 polls, a terminal run and an elapsed deadline. The existing real-server smoke remains in Phase 0. No production code, workflow behavior or parity status changes.

### Phase 161-R — Explicit node references respect their present node map

When the expression context includes the `$node` map, an explicit `{{$node.id.field}}` reference no longer falls back to a same-named field in the incoming payload when the node or field is absent in the map. This also applies to function heads and resolution previews; a default expression can handle the missing value. Direct input paths and generic paths retain their prior meaning, as do standalone callers without a node map. The graph and linked workflow chat smoke renders a reference to a not-yet-executed node with a same-named input field deliberately present, over two graph runs and a chat turn; verifies the real node reference and the explicit input path separately. Implementation: `src/workspace_vars.rs`; smoke: `tests/studio_phase161_node_scope_alias_smoke.py`. No schema, migration, dependency or UI change.

## Phase 162-R — Expression picker workspace consistency

Expression preview and upstream field discovery use the saved workflow's workspace. A conflicting explicit workspace is refused before reading history or variables. Omitting the workspace infers the saved workflow's actual home. Unsaved workflow previews keep their selected workspace and supplied context, without looking up run history for a missing workflow. Runtime graph and linked chat already use their workflow workspace; the regression checks both still do. Instance-wide role policy is unchanged; this is not per-workspace access control. No schema or dependency change.

## Phase 163-R — Scalar input operands for conditional expressions

The existing `if_equal` may compare against a scalar `input.path` and choose either a scalar literal or an input field. All three operands must resolve, including the unchosen branch; array/object, missing, credential-shaped operands and reference paths with a sensitive key name are refused. Values are not reinterpreted as expressions and type equality is exact (a number is not numeric-looking text). Quoted `input.path` stays literal. Only the conditional and the previously supported numeric arithmetic allow input references as operands; no variables, arbitrary expressions, node-reference operands or compound conditions. The catalog still contains 35 functions. Preview, graph and linked workflow chat exercise the same renderer. Existing literal expressions are unchanged; previously unresolved valid conditional input operands can now resolve. No schema or dependency change.

### Phase 164-R — Copy a bounded static linear selection

The existing Ctrl/Cmd+C and Ctrl/Cmd+V actions now also copy and paste a connected chain of two to sixteen Set fields or Timed wait nodes. The group clipboard is in-memory, restricted to the same workspace and at most 128 KiB, with no copied pinned output. It requires one linear entry and main-port edges; routing, branching, agent bindings, output schemas and model repairs are refused. A paste after one ordinary non-routing node keeps the original graph, reserves fresh IDs and adds a new chain on its own branch, preserving relative positions within the canvas bounds. One undo record covers the entire paste including any required existing schema bump. The limit is 100 nodes and fewer than 100 edges; the old single-node browser clipboard is unchanged. It does not copy arbitrary groups, remap references, clone a workflow, or persist the group across restart. Rust graph-validation tests, contract tests and a browser smoke exercise real pointer/keyboard selection, refusals, pin exclusion, undo, save and execution of both branches by the graph and linked chat. No schema/database/dependency change.

### Phase 165-R — Duplicate a bounded static selected chain

Ctrl/Cmd+D and the existing Duplicate Selected Node command now act on a multi-selection when it forms the same 2–16 connected Set/Wait chain accepted by Phase 164-R. A direct duplicate captures configuration without pins and branches from the original predecessor, with unique IDs (including repeat duplication), the same workspace, graph and geometry bounds, and one undo. It never reads or writes the persisted single-node clipboard or replaces the in-memory group clipboard. The API graph and linked chat use the unchanged engine. Browser coverage rejects invalid selections, preserves a different copied group across a duplicate, duplicates twice, undoes the last group, saves, and runs through both entry points. Arbitrary nodes, branching groups, error routes, group-to-subworkflow, automatic collision avoidance and reference remapping remain outside this phase. No new dependency, schema or migration.

### Phase 166-R — Select nodes with a rectangle

Shift+left-drag with a mouse on an empty canvas area draws a transient rectangle. On release, only rendered node centers inside the rectangle (clipped to the viewport) are selected, independent of zoom and drag direction. The current inspector node stays primary if included; otherwise the first matching node becomes primary. A small rectangle or no matches leaves the selection alone, and Escape, pointer cancellation/loss, a second pointer, wheel zoom or a workflow change discards an unfinished selection. Ordinary blank dragging still pans; the existing click, touch, port, group move and keyboard behaviors remain. Browser coverage exercises actual pointer events, cancellation, reverse drag after zoom, unchanged graph positions, group duplication, save and linked chat execution. Rectangle selection itself does not edit the workflow or create an undo entry. This is a mouse gesture; touch rectangle selection, selecting obscured nodes by other means and arbitrary group-to-subworkflow are not added. No schema or dependency change.

#### Phase 166-R qualification repair — rental admission and recovery race

The pull-request qualification on the reconciled base failed in the existing Phase 55 fake-provider smoke: an approved 402-refused rental became unconfirmed with a restart diagnostic while the same server was still alive. The approval previously inserted the row and awaited audit before claiming it, allowing the janitor to see an apparent abandoned creation. Approval now claims the new row in the same store lock and accepted work is detached from the HTTP request; the janitor re-reads current state and claims recovery within that lock rather than trusting its old list. No provider network call occurs under the store lock. The Rust regression exercises claimed, terminal, running, unknown and resumable creation handling; the existing fake-provider graph/agent smoke repeats definite refusals around janitor ticks and retains recovery and cost assertions. Still only a single-server driver registry, no cross-host rental coordination or real-provider qualification.

### Phase 167-R — Narrow provider-key literal revision fence

The common revision persistence gate now also refuses a token-shaped `sk-` prefix at the existing word boundary followed by at least 20 ASCII alphanumeric characters within a contiguous alphanumeric, hyphen or underscore token. It walks string values and object keys (including nested arrays), before the transaction and serialization into the revision store, after the Phase 130 expression-specific check. This covers direct Set values/keys and direct LLM prompts without applying the broad `Authorization:`/`Bearer ` detector to ordinary documentation or short examples. The threshold is a conservative implementation decision, not a proof that matched text is a credential or that all credentials are detectable. The real-server smoke verifies new and replacement refusals with no fixture echo or stored revision, accepts documentation, and runs the retained clean revision in graph and linked chat. Historical revisions, raw run inputs, other credential formats and encoded or split literals are outside this fence; no retroactive deletion, generic secret detector, dependency, schema or migration is claimed.

### Phase 168-R — Clipboard copies retain configuration, not pins

The shared `copyOfNode` path now strips `pin_enabled` and `pinned_output`, including on individual Duplicate/Copy and group Copy/Duplicate. The original node is unchanged. A copied configuration is bounded at 128 KiB, and a narrow iterative scan rejects long `sk-` provider-key-shaped strings and object keys (20 ASCII alphanumeric characters within one token), matching the intent of Phase 167-R. Single-node copy still uses the existing browser clipboard across workflows. Paste normalizes an accessed legacy clipboard entry, removing old observed pins and rewriting only the cleaned configuration; an unsafe or malformed entry is discarded before mutation. Browser coverage exercises real copying, duplication and undo of a pinned node, old observed data, refusal of a credential-shaped legacy key, and both runtime entry points. Other browser history, unaccessed clipboard entries, raw inputs and other credential formats are not retroactively erased. No schema, dependency or migration.

### Phase 169-R — Preserve operator DLQ decisions during replay settlement

Successful replay settlement now conditionally updates only an existing non-dismissed entry. A later operator dismissal (including its timestamp) or deletion remains authoritative, while the successful run itself still returns success. The SQLite update is conditional at write time, including when another process operates on the same database. This is not cancellation, replay deduplication or durable settlement after restart. Unit coverage exercises normal settlement, dismissal and deletion; a real-server smoke gates a replay using a local HTTP stand-in and exercises the concurrent operator actions through the existing APIs. No schema, dependency or migration.

### Phase 170-R — Atomic skill rollback

The shared rollback path used by the operator API and agent tool reads the selected version, updates validated skill content while preserving current activation in SQL, and records and reads the new version inside a single write transaction. A rejected history insert therefore leaves both skill content and history unchanged. Unit and real-server regression coverage inject a failed history write before allowing a successful restore, check the disabled state and verify the exact history snapshot after restart. Other skill create/edit and standalone snapshot paths are not changed by this phase. No schema, dependency or migration.

### Phase 171-R — Atomic recorded skill creates and edits

The Studio create and legacy full PUT APIs, content editor, portable import and agent skill create/update use write-transaction helpers to persist validated content and history together. The standalone snapshot reads its source and resulting record within its write transaction. Agent edits preserve activation at write time; the legacy full PUT still explicitly sets its enabled field and the content-only editor still preserves activation. Low-level unrecorded registry calls remain available to internal callers. Unit coverage injects denied history writes in the agent tool path; a real-server smoke exercises failed create, failed full and content-only edits, successful retries and exact persisted snapshots after restart. No schema, dependency or migration.

### Phase 172-R — Atomic admission of partial DLQ replays

A replay from the failed node with a known failed step now checks that the entry still exists and is not dismissed inside its admission transaction, applies the same workflow admission checks as a normal run (schema/fixture, plan mode, stop target, queue capacity), and restores ready prefix outputs before committing. A failed restoration no longer leaves a newly queued run that another worker can claim. Rust coverage injects a restoration failure and then uses an independent SQLite connection to claim only the failed step after a successful retry; a real-server smoke checks the same failure against a revision with a repaired target, verifies that the prefix retained its saved output and was not attempted, and checks the run count. The existing partial replay selection and current-revision semantics are unchanged, including their limits with changed graph structure. Full replay admission and restart-safe settlement are not changed. No schema, dependency or migration.

### Phase 173-R — Restart-safe DLQ replay settlement

Both full and partial DLQ admissions retain their source run in `runs.replay_of` and emit an explicit `run.dlq_replay` event in their admission transaction. The marker distinguishes ordinary run replays, which must not close DLQ entries. Worker completion attempts a separate best-effort projection of a successful replay; reading an entry or listing the DLQ repairs missed projections, including after restart. The greatest successful linked run ID wins, so an older completion cannot replace a newer successful replay. Dismissed and deleted entries remain authoritative. A failed projection never causes the workflow to execute again. Unit coverage distinguishes ordinary replay from two linked successes and injects a projection failure; a real-server smoke admits a replay with external workers absent, restarts with a local worker, injects and repairs projection failure, and verifies exact run count and persisted entry. Historical unmarked replay attempts cannot be inferred; no new retry/deduplication guarantee, migration or dependency. No performance benchmark or claim.

### Phase 174-R — Reject stale partial DLQ prefixes

A partial replay with a known failed node now checks the original run input, schema and workflow permission mode, continued existence of the failed node, and exact saved candidate node bindings and incoming edges, before any admission. Expired source content is refused. Changed inputs or saved prefixes require an explicit full replay (409); a repaired failed node or downstream configuration can still be used with an unchanged prefix. This deliberately replaces the former partial replay with a changed override input, which could silently substitute the old trigger output. The earlier Phase 31 smoke now verifies rejection and explicitly requests a full replay with its new input. The new Rust and real-server tests check rejection without a new run, explicit fresh execution and successful partial reuse of the unchanged prefix. External data, credentials, runtime variable values and provider state are not proven unchanged; this is a conservative document/input fence, not a claim of deterministic replay. No schema, dependency or migration.

### Phase 175-R — Bounded recursive workspace name search

`fs_find` is an opt-in native read tool, available through the existing catalog and permission checks to graph agents and workflow-linked chat. It searches literal case-sensitive file and directory names (not contents) below an optional relative directory. The walk does not follow symlinks, checks workspace path and dedicated sandbox ownership at each hop, excludes private sessions, nonregular entries and credential-shaped/control-character paths, and caps inspection at 1,000 entries, depth eight, 100 matches and 4,000 encoded match bytes. Returned paths are workspace-relative and sorted; a traversal/output limit or unreadable subtree is reported as truncated. There is no claim of completeness past limits, kernel-level race protection in shared mode, or recursive full-text search. Unit coverage tests filters and bounds; local stand-in smoke exercises both graph and linked chat, plus an operator-owned subtree and alias under the dedicated UID sandbox when run as root. No schema, dependency or migration.

### Phase 176-R — Bounded recursive workspace text search

`fs_grep` is an opt-in native read tool for graph agents and workflow-linked chat. The same bounded traversal as `fs_find` checks relative paths, excludes private sessions and symbolic aliases, and applies dedicated sandbox ownership before descending and reading. It returns only relative file paths and one-based line numbers for a literal case-sensitive single-line query, never excerpts. Text reads are limited to 64 regular UTF-8 files, 256 KiB per file, 1 MiB total, 1,000 directory entries, depth eight, 100 locations and 4,000 encoded match bytes. Oversized, unreadable, linked or non-text files and incomplete traversal are reported as truncated; paths and line numbers are sorted. Opened files are checked again, including inode and hard-link checks on Unix. Linux verifies the opened file's path through `/proc/self/fd` before reading, and Linux x86-64 uses nonblocking, no-follow open flags. This is not a race-free filesystem sandbox in shared mode or a full indexing/regular-expression engine. The native unit covers limits, private paths, multiline rejection, hard links, case and locations; the stand-in smoke exercises graph and linked chat plus the dedicated UID sandbox as root. No schema, dependency or migration.

### Phase 177-R — Trusted workflow-chat run provenance

A workflow-chat turn passes its server-admitted user message ID, thread ID and workspace to a separate, keyless full-run admission method. The database records the origin beside the run before settling any steps, in the same immediate transaction; an invalid or duplicate origin or an insert failure rolls back the run. The ordinary saved user message may remain if run admission fails, as before. A live scope check requires the original session, workflow and workspace still to match, and the user message to belong to that session. The relation is removed on deleting a run, session or source message. No backfill from historical assistant run links or forks; ordinary graph, replay, subworkflow and published runs have no origin. Nothing exposes message contents or a new HTTP route. SQLite user_version 73; no workflow schema or dependency change. Unit and smoke cover atomic rejection, ordinary and streaming turns, replay, forks, and deletion.

### Phase 178-R — Scoped prior message search

Phase 178-R adds `session_message_search`, an explicitly enabled native read tool for workflow-linked chat agents. The run's trusted origin is revalidated in the same SQLite statement that selects at most 100 prior user/assistant messages from that one thread, plus a truncation sentinel. The origin message and later inserts are excluded by the message rowid fence; graph, replay, and subworkflow runs without an origin refuse the tool. Literal ASCII case-insensitive queries return at most five bounded UTF-8 snippets (320 bytes each); credential-shaped messages are skipped and other text is scrubbed before matching. No arbitrary thread/workspace input, attachments, whole transcripts, or cross-workflow content access. The existing title search is unchanged. No new route, dependency or schema. Unit and local stand-in smoke exercise grants, literal matching, bounds, later-message exclusion, denial and redaction.

### Phase 179-R — Read-only schedule discovery for agents

Phase 179-R adds the opt-in native `schedule_list` read tool for graph agents and linked workflow chat. A single SQLite statement binds both schedule registrations and routines to the run's workflow and the workspace captured by the worker, rejecting stale scope. It reports at most ten rows in stable source/ID order with the stored schedule expression, enabled flag and last/next timestamps; it omits invalid historical or credential-shaped rows and reports truncation. No names, inputs, secrets, HTTP configuration, event payloads or other-workflow records are returned. It neither creates nor changes a schedule nor queues any run. This is a read-only Studio schedule view, not the operator-only lower-level scheduler or agent-managed cron. Unit and local stand-in graph/chat smoke cover scope, bounds and unchanged disabled schedules. No schema, dependency or new route.

### Phase 180-R — No hidden routine permission republication

Phase 180-R removes the hidden workflow republication performed by a routine following the latest revision. Before admitting a non-plan run, both pinned and latest-revision routines must match the selected workflow's existing workflow-level permission mode. A mismatch records a blocked history row and returns a conflict without publishing, queuing or performing a write; a due schedule advances its slot as before. An operator can explicitly publish a matching revision or edit the routine mode. Matching runs keep the selected revision; plan-only previews, node overrides and child workflow modes are unchanged. This intentionally changes behavior for existing unpinned routines with mismatched modes. No new route, workflow schema, SQLite migration or dependency.

### Phase 181-R — Narrow provider-key fence at run admission

The Phase 167-R detector also rejects long provider-key-shaped literals in new run input, including nested object keys and values, and raw run idempotency keys. The ordinary admission path checks before looking up an idempotency key; the shared `seed_run` checks before inserting run rows. Published caller keys remain hashed as before. This is not generic secret detection, a change to output validation or a historical-data purge. New runs carrying these shapes (including replays of old input) are refused rather than silently rewritten. Short fixtures still exercise the earlier downstream guards. Native schedule creation also rejects long provider-key-shaped registration keys. Due historical matches are recorded as skipped, advance their cursor, and mask the key in the scheduler batch result so that unrelated schedules continue. The operator can still pause historical registrations by their existing key; no historical data is purged. Unit and real-server smoke cover nested values and keys, an idempotent repeat, rejection before a new row, sanitized errors, and native schedule creation and legacy batch behavior. No schema, dependency or new route.

### Phase 182-R — Bounded OpenAPI YAML block parsing

The existing independent YAML subset reader permits leading `*` and `&` in supported literal and folded block descriptions rather than treating their text as YAML indirection. Direct unquoted anchor/alias prefixes in mapping keys, values and sequence items outside such blocks are refused. The recursive block parser, including inline sequence mappings, caps depth at 64. The existing flow scalar subset, whitespace/comment normalization, size bound and credential-prose filtering are unchanged; no general YAML parser or expansion of aliases is claimed. Rust tests verify literal markers, quoted strings, refusal and depth; the real-server import smoke tests preview, rejection without storage and subsequent healthy import. No schema, dependency or new route.

### Phase 183-R — Exact-string field operands for text expressions

The existing bounded deterministic filters `replace`, `split` and `join` now accept unquoted `input.path` references as arguments. Those references resolve once from current input, including supported list positions, and must name exact strings of at most 16 KiB. Sensitive path names and credential-shaped values are refused; arguments, intermediate and final results retain existing shape checks and output limits. Missing or wrong-typed references leave the expression unresolved. Quoted `"input.path"` remains literal; a referenced string containing a template token is never reinterpreted. The same renderer serves graph and workflow-linked chat; the catalog advertises the supported references. No arbitrary operand evaluation, new functions, schema, dependency or route. Unit and real-server smoke cover strict typing, bounds, one-pass results, sensitive names, preview, graph and linked chat.

### Phase 184-R — Signed integer division overflow

The deterministic `divided_by` expression now refuses the signed 64-bit minimum divided by -1, for literal and referenced integer operands. Previously the checked remainder failed and the fallback returned a floating-point value instead of leaving the token unresolved. Representable exact integer quotients and ordinary fractional division are unchanged. Unit and real-server smoke cover preview, graph runs and workflow-linked chat. This is a narrow signed-integer correction, not arbitrary-precision arithmetic. No schema, dependency or new route.

### Phase 185-R — Scalar fallback and integer-sized expression arguments

`default: input.fallback` supports existing scalar types (including explicit null and bounded strings). `truncate`, `slice` and `round` accept exact integer input references in their existing argument positions. The renderer resolves input paths once, rejects sensitive path names and credential shapes, and applies each function's existing bounds and type checks. Missing references leave the whole token unresolved even when a default would not be selected; strings that contain tokens are never evaluated a second time. Quoted paths remain literals. No arrays or objects as fallback references, numeric string/float coercion for integer arguments, general operand expressions, schema, dependency or route. The same renderer is used by preview, graph and linked workflow chat.

### Phase 186-R — Restore private profile panels after the Studio redesign

The redesign hid the old inspector even when a profile principal signed in. Profile login now places the existing goals, Kanban, routines and local-agent panels into a private, scrollable section with the signed-in profile name. The workflow header, rail, canvas and global workflow keyboard shortcuts do not operate in that role; sign-out remains available. Owner/editor/viewer Studio layout is unchanged. Existing profile APIs and the live scope checks are unchanged. A Rust scope regression and browser smoke at desktop/mobile widths exercise login, access to the existing panels, a goal mutation, profile switching and workflow-control exclusion. This does not implement agent-driven goals or a new authorization scheme.

### Phase 187-R — Authenticated owner legacy panels

The existing Skills and Tools / MCP tabs in Explorer display the legacy saved-revision skill administration, enabled effect approval, and configured pinned MCP catalog and pure fixture panels for an authenticated Studio owner. Editor and viewer logins skip the old owner-only schedule, webhook, MCP and skill administration initialization. The server's route authorization and fixture limits are unchanged; no new top-level control. With sign-in off, the authenticated legacy controls remain unavailable. A real-browser smoke uses local pinned fixtures and tests owner versus editor/viewer/profile scope.

### Phase 188-R — Exact date expression field operands

`date: input.format`, `date_in: input.zone` and `date_add: input.amount, input.unit, input.zone` accept the existing argument types from the current input. Mixed literal and reference arguments work; amounts must be exact signed integers and date strings are bounded at 64 bytes. Missing, sensitive-name, credential-shaped, wrong-typed and unknown-zone values are refused, leaving the token unresolved. Arithmetic on arguments and recursive template expansion remain unavailable. The catalog exposes the new guidance without layout changes, and preview, workflow runs and linked workflow chat share the renderer. No schema, route or dependency change. Rust and real-server smoke cover fixed offsets and the existing named-zone calendar rule.

### Phase 189-R — Exact dynamic list field selection

`pluck: input.field` selects one exact top-level key from each list item. A dot in the selected key is literal, not traversal; a missing key still produces null. Dynamic names must be nonempty text up to 256 bytes, contain no control characters or credential-like key names, and are resolved once from the current input; the source list is bounded to 1,000 entries. Unresolved or rejected references leave the token unchanged. Existing quoted literal operands are unchanged. The catalog, preview, graph execution and linked workflow chat use the shared renderer; no new function, route, dependency or schema. Unit and running server smoke cover exact selection, missing data, scope guards and nonrecursive output.

### Phase 190-R — Sensitive-name fence for numeric expression operands

The five existing binary arithmetic functions now reject sensitive path segments in a referenced second operand before looking up the value, matching the existing scalar/text rule. Previously a numeric value under a name such as `password` was accepted because the shape check is for strings. All five functions, nested paths, the non-sensitive case, preview, graph and linked chat are covered by regressions. The existing conservative name heuristic also refuses names such as `token_count`; use a non-sensitive alias for ordinary numeric data where appropriate. This changes only numeric argument references, not literals, the initial input value of a template, general payload storage or any other secret boundary. No schema, route or dependency change.

### Phase 191-R — Exact boolean expression composition

The expression catalog adds `bool_and`, `bool_or` and `bool_not`. The binary functions accept one exact boolean literal or input-field reference, and the unary function accepts no argument. Both binary operands must be valid booleans even if one determines the result; unknown references, sensitive names and string/number coercion are refused. For example `{{input.decision | if_equal: 'yes', true, false | bool_and: input.approved | if_equal: true, 'go', 'stop'}}`. The same renderer serves Map Data preview, graph execution and linked workflow chat, and the existing picker lists the Logic group. This is bounded linear boolean composition, not nested arbitrary condition expressions, evaluation of code or a new node. No schema, route or dependency change.

### Phase 192-R — Actual field references in the input pane

The existing input pane fetches the same workspace-scoped upstream-fields catalog as Map Data on opening a node or changing its scope. It lists explicit `$node`, `input` and `trigger` tokens as text, with the existing context shortcuts preserved. Search filters labels and tokens, and clicking inserts at the current parameter caret. No payload excerpts or credential values are displayed. A late response for an old workflow/node/workspace or closed inspector is ignored; the periodic editor refresh neither fetches again nor replaces the catalog buttons. Close/reopen the node to refresh data after a run or pin change. Unsaved nodes display the existing shortcuts and an honest status. No drag from this pane yet, no new table/JSON renderer, route, dependency or schema. Browser smoke verifies search, stable buttons and insertion; saved graph and linked chat consume the token.

### Phase 193-R — Drag real input field references

Drag actual field references from the separate input pane onto the same supported text parameters as the Map Data picker. The last edited field preserves its selection; a different field appends. Generic shortcuts and unsupported fields are not drag sources or targets respectively. The custom payload is accepted only when it matches a connected source from the same open workflow/node/workspace catalog; arbitrary custom drags are ignored. The existing click alternative and visual shell are retained. Evidence: `web/n8n-shell.js`, `web/expression-picker.js`, `src/studio_expressions.rs`, `tests/studio_phase193_input_drag_smoke.py` and `tests/e2e/phase193_input_drag.cjs`. Native browser drag, foreign custom transfer rejection, saved graph and linked workflow chat are covered by the registered regression. No drag from table/JSON views, no new routes, dependency or schema.

### Phase 194-R — Nested explicit input catalog paths

The shared upstream-fields catalog now supplies explicit `$node` references for nested objects and array positions, not only top-level output fields. Additional descendants are limited to 256 per upstream record, six levels, 16 positions per array, and 512 bytes per path. Only addressable ASCII segments are offered; dotted/empty keys and credential-shaped names are not suggested as explicit tokens. New descendants carry no value previews. The existing legacy catalog and resolver remain unchanged, including manually authored paths outside these presentation limits. Evidence: `src/studio_expressions.rs` (bounded catalog unit regression), `tests/studio_phase194_nested_input_catalog_smoke.py` (public catalog API, actual graph and linked chat). Both editor mapping surfaces consume the existing catalog without a route or UI change.

### Phase 195-R — Mask opaque values in passive catalog previews

The shared data mapping catalog already checked recognizable credential-shaped values. It now also masks previews of fields below a name matching the existing sensitive-name heuristic (plus credential/credentials) and complete object/array previews when a contained key matches. This prevents passive discovery of opaque values below such names, including nested structures. The conservative heuristic also masks ordinary fields such as token counts; exact field reference labels remain available. Additional Phase 194 descendants still have empty previews. This is a passive catalog boundary, not a change to expression evaluation, execution inputs or stored data; it does not identify every possible secret under arbitrary names. Evidence: `src/studio_expressions.rs`, `tests/studio_phase195_catalog_name_mask_smoke.py` (catalog response, ordinary graph and linked chat). No route, schema, UI or dependency change.

### Phase 196-R — Functional input catalog views

The existing Schema tab retains reference buttons and shortcuts. Table displays real reference buttons with their existing masked preview strings, while JSON displays read-only reference/preview records. Both apply the same search, exclude generic shortcuts, cap visible records at 250 and disclose that the view represents catalog previews, not the complete typed input payload or item stream. Empty additional previews become an em dash or JSON null. Reference buttons preserve click and scoped drag, and all content uses text insertion rather than HTML. Opening a node starts on Schema; no new catalog fetch on tab changes. Evidence: `web/n8n-shell.js`, `web/n8n-shell.css`, `src/studio_expressions.rs` (serialization regression), `tests/studio_phase196_input_catalog_views_smoke.py` and `tests/e2e/phase196_input_catalog_views.cjs` (browser, masking, search, mapping, real graph and linked chat). No raw input viewer, separate item table, route, schema or dependency.

### Phase 197-R — Fence inline expression preview responses

The inline node-editor preview now captures the selected workflow, node, workspace, actual field and template string for each request. Only the current connected field and same open inspector context can receive the result/error. Changing the target/template clears the old preview immediately; closing or reopening clears it and invalidates old requests. The periodic timer coalesces identical in-flight requests but can refresh once a request finishes. This does not cancel an already-sent request or change server authorization, expression semantics or persisted data. Evidence: `web/n8n-shell.js`, `src/studio_expressions.rs` (request-local preview unit), `tests/studio_phase197_expression_preview_scope_smoke.py` and `tests/e2e/phase197_expression_preview_scope.cjs` (delayed browser response, duplicate request guard, close and saved graph/linked chat). No route, schema or dependency change.

### Phase 198-R — Fence Map Data preview during debounce

The separate Map Data picker now invalidates pending preview responses and clears its preview as soon as the mapped field changes, including the debounce interval before the next request. Responses must match the current field, template, workflow/node/workspace and generation. The picker closes and clears on leaving or reopening the node editor or replacing the document. Identical pending preview calls are coalesced; server work is not cancelled. Evidence: `web/expression-picker.js`, `web/n8n-shell.js`, `web/editor.js`, `src/studio_expressions.rs` (request-local template unit), `tests/studio_phase198_map_preview_scope_smoke.py` and `tests/e2e/phase198_map_preview_scope.cjs` (delayed browser responses, saved graph and linked chat). No route, schema or dependency change.

### Phase 199-R — Fit canvas around visible controls

Fit to view uses the measured node sizes (with the existing minimum bounds) and viewport-relative rectangles of visible canvas controls, tool stack, minimap, Run, and profiler summary. It picks a clear rectangle maximizing scale, with a bounded gap and comfortable anchor where possible. Both Canvas and Split retain their existing design; only the camera changes, not stored node/group positions. The existing minimum zoom is preserved, so oversized graphs on small screens may still need manual panning; no promise of fully fitting those graphs. Evidence: `web/canvas-ergonomics.js`, `web/editor.js`, `src/model.rs` (position round-trip), `tests/studio_phase199_fit_canvas_overlays_smoke.py` and `tests/e2e/phase199_fit_canvas_overlays.cjs` (measured browser rectangles, unchanged graph and linked chat). No route, schema or dependency.

### Phase 200-R — Scope the primary rail overlay to a Studio view

A change between Canvas, Split and Chat closes the primary rail panel (Workflows/Explorer) and clears the corresponding pressed indicators. Selecting the already-active view is not a transition; users may explicitly reopen the rail in any view. Separate managers are left untouched because a form may have unsaved content. The existing layout, chat thread and draft, workflow and node-editor commit behavior are unchanged. Evidence: `web/studio-views.js`, `web/n8n-shell.js`, `src/studio_chat.rs` (persistent linked thread regression), `tests/studio_phase200_view_rail_scope_smoke.py` and `tests/e2e/phase200_view_rail_scope.cjs` (real rail and view controls, thread draft preservation, canvas execution and linked chat). No route, schema or dependency.

### Phase 201-R — Long breadcrumb names

The existing header allocates a bounded flex share to the workspace selector and a shrinkable workflow name input. At compact widths the workspace caption is hidden visually; the select keeps its accessible name. The revision label may be ellipsized rather than covering the neighboring controls. The saved name is never shortened. Evidence: `web/index.html`, `web/n8n-shell.css`, `src/model.rs`, `tests/e2e/phase201_header_breadcrumb.cjs`, `tests/studio_phase201_header_breadcrumb_smoke.py`. The browser regression checks 390–1920 px, actual field values, saving a long name, then graph and linked chat execution. No schema, route or new dependency.


### Phase 202-R — Published chat attachments

A published **chat** with `auth_env_var` configured may receive selected UTF-8 text attachments on send. The browser uses `POST /api/run/{slug}/with-files` with the publication bearer, one multipart text field named `payload` (a JSON value, at most 16 KiB), and up to four `files` parts (`.txt`, `.md`, `.log`, non-empty, at most 256 KiB each). The server supplies the top-level `file_id` and `attachments`, stores them in the workflow's own File Vault, and submits that same workflow; the published chat retains its SSE answer. Do not send `Idempotency-Key` on this multipart route, and do not automatically retry an ambiguous call. The existing JSON endpoint and its authorization semantics remain unchanged; a workflow's own expressions can still use any other input the caller supplies. Selecting or removing an attachment does not write to the vault. Anonymous publications show a disabled attachment control; form mode and binary files are not supported. The existing per-workspace file count and shared inbound body-memory cap apply, with receipt recovery after ambiguous submissions. No public generic upload route, no dependency or schema changes. Validation: `tests/studio_phase202_published_attachments_smoke.py`, `tests/e2e/phase202_published_attachments.cjs`, and Rust parser tests in `src/published_apps.rs`.


### Phase 203-R — MCP stdio peer group teardown

All stdio calls already pass through `integrations/mcp_call.py`, including connector Check, graph `mcp_tool` and workflow-linked chat. The helper launches a session/process group, then on normal close (including a protocol timeout) sends TERM, waits for at most one second without reaping its leader, and sends KILL before reaping it. Waiting without consuming the leader's status reserves its PID/group ID; a platform without WNOWAIT uses a bounded grace without polling. Both pipes and the selector are closed. A process that has already left its group, a helper killed outright or an uninterruptible process cannot be claimed stopped by this mechanism. No changes to the environment allow-list, connector approval, or MCP v2 fixture guard. Tests: `tests/test_mcp_stdio_cleanup.py`, `src/workflow_mcp_tool.rs` and `tests/studio_phase203_mcp_stdio_cleanup_smoke.py`. Only local fixtures, no external provider runs.


### Phase 204-R — MCP stdio write deadline

The same absolute deadline covers writing initialize, notifications and tool requests to a nonblocking stdin pipe and reading the answers. If a peer stops reading, the helper returns `timeout` and its `finally` runs the normal group teardown from Phase 203-R. The Rust outer timeout remains a last-resort bound, not a process-isolation guarantee. Tested locally with a 4 KiB pipe and a 30,000-character argument; the previous helper blocked past its 300 ms deadline and the enclosing subprocess limit, whereas the corrected helper returned a timeout and the fixture's group stopped executing. No benchmark or external provider test; direct helper SIGKILL and detached child limits remain.


### Phase 205-R — MCP stdio helper-loss guardian

The stdio helper starts a separate group leader (`integrations/mcp_stdio_guard.py`) and sends bounded configuration through a private control pipe; the guarded peer receives the same authorized environment and protocol pipes, not the control or readiness descriptors. Loss of the helper closes the sole writer, so the guardian kills its own group while its PID reserves the group ID. Normal close and the phase 204 deadline are retained. Direct Linux fixture tests cover normal/timeout/blocked write and abrupt helper SIGKILL, as well as executable failure; the real-server graph/chat smoke kills only the identified transport helper. This does not confine a malicious peer or cover a killed guardian or escaped descendants. No new dependency, schema, paid service or change to Hermes qualification.


### Phase 206-R — Refuse duplicate mapping keys in YAML API import

`src/integrations_hub.rs` refuses a repeated key in a single supported YAML mapping before inserting its value, for both preview and save requests. This avoids silent last-value-wins selection of endpoint, server or authentication declarations. The error is generic and does not include the key. Same key names in separate mappings/sequence items and literal lines in block scalars remain valid. The narrow YAML grammar, JSON behavior and credential checks are otherwise unchanged. CI registers a real-server smoke for rejected preview/save and valid imported HTTP action on canvas and linked chat using a local fixture. No new dependency, schema, route or provider account.


### Phase 207-R — Own and close shell reader tasks

`shell_run` still drains limited tails while the command is running, but each reader is now owned by an abort-on-drop guard. A child retaining the pipe after command completion can no longer cause a detached reader to survive a two-second collection timeout. Both readers collect concurrently; timed-out readers are aborted and joined, and cancellation also aborts them. Normal output is unchanged; a timed-out pipe returns the previous empty-output behavior. The Linux regression uses an explicitly enabled shared shell and a local scripted model to inspect reader file descriptors after canvas and linked-chat runs. It cleans its own background child, and does not assert shared-mode process isolation or change the sandbox/Hermes gate. No schema, dependency or API change.


### Phase 208-R — Fail closed when sandbox shell cleanup is uncertain

`src/sandbox.rs` treats visible `/proc` scan errors or malformed UID evidence as uncertain/occupied instead of clear (except a disappearing PID), and keeps the existing conservative policy for zombies. `src/agent_runtime.rs` checks the final cleanup result under the sandbox lock and returns a conflict if the dedicated UID cannot be confirmed clear. The command may have run; no rollback or retry is implied. The next tool still checks the UID on admission. Shared mode has no dedicated UID and no new guarantee. Unit tests use a synthetic proc directory; the root-only CI smoke uses its own deliberately unreaped test child to force uncertain occupancy in graph and linked-chat shell runs, then reaps it and checks genuine success on a normal run. No change to schema, dependencies, Hermes or the ACP harness completion path; proc visibility and real infrastructure qualification remain limitations.


### Phase 209-R — ACP chat requires confirmed sandbox cleanup before terminal success

`src/harness_api.rs` retains the sandbox lock in the blocking cleanup task and checks the final cleanup result. When the UID scan remains occupied or uncertain, the turn record is `cleanup_unconfirmed`, its native session ID is cleared, and the receipt is failed with a notice while preserving available partial text and tool evidence. This also applies when the protocol cancellation itself was requested; it does not imply rollback or confirmed termination. Once admission is again safe a fresh native session may start, not load the uncertain session. The root-runner test uses the existing local fake ACP harness and one controlled unreaped child of its reserved UID. Normal turn outcomes remain intact. ACP is still intentionally limited to chat, and the fixed Hermes adapter, graph rejection of ACP, operator permission controls, cgroup gate, schema and dependencies are unchanged.

### Phase 210-R — Refuse duplicate JSON object keys in API-spec import

`src/integrations_hub.rs` uses a recursive serde visitor before constructing a JSON Value; keys decoded to the same string cannot overwrite each other. `src/integrations_hub_api.rs` preserves the raw JSON envelope through admission and then uses that visitor, while `fetch_spec` asks the HTTP helper for UTF-8 document text rather than its ordinary parsed body. Duplicates in a single object are refused before package preview/save with a generic error, and separate objects may repeat keys. JSON text beginning with an object is no longer treated as YAML after a parse error. Already parsed values passed to internal APIs cannot reveal discarded duplicate keys. No general duplicate policy for unrelated JSON APIs or workflow HTTP response payloads. The smoke covers textual and object inputs, raw envelope duplicates and local HTTP download, then a valid action on the graph and in linked chat. No schema, dependency, external account or gate change.

### Phase 211-R — Preserve original JSON for n8n import

The Studio sends the converter textarea as text; `src/integrations_hub_api.rs` checks the raw request envelope and `decode_n8n_source` checks text exports with the unique-key JSON visitor. Existing wrapped objects and bare export objects remain compatible. Duplicate keys, including escaped equivalent names, return a generic refusal before conversion or persistence. The existing request-size limit still applies to the encoded envelope (text escaping can increase its size). Imported graph execution and linked chat use the same existing plan-mode conversion; no new node or semantic parity claim. The browser smoke checks the actual submitted source and API result. Rust and full smoke are registered, not yet verified locally. No dependency, new route or external n8n instance.

### Phase 212-R — Preserve package source before integrity verification

The package digest is intentionally canonical, so a parser that silently keeps the last duplicate value can make ambiguous source appear hash-valid. Package inspect/import now use the unique-key visitor on the raw HTTP envelope and on the package string before canonical validation. The Studio sends its pasted/file source unparsed and uses the submitted text for post-import navigation, while existing object clients remain supported. The encoded request cap is unchanged; escaped source text can add overhead. Dry-run and actual import both validate before writes; source already reduced to a Value elsewhere cannot recover discarded duplicates. Digest semantics, workspace authorization, mapping, plan-mode/import behavior and existing nontransactional import limitation are unchanged. The registered smoke exports a real package, rejects structurally ambiguous but digest-valid variants, inspects/preview-imports from the browser, imports a unique source, and runs graph/linked chat. No dependency or schema change.

### Phase 213-R — Fence package import to reviewed source

The package import assistant now discards its inspection and mapping buttons after a source edit or file selection and ignores stale inspection responses. File reads carry the same generation fence. The reviewed source text and target import URL are captured together with the digest and its own maps. Preview and import must still match the reviewed source and current target URL; a request already submitted is not cancelled. An optional expected_sha256 request field is checked against the package canonical digest before store admission, returning conflict for a changed package; callers omitting it keep independent import semantics. Existing validation still checks integrity and mapped resources. This is a source fence, not a signed approval, a snapshot of provider/credential configuration, a new authorization boundary or a transaction across package writes. Browser regression edits a reviewed source and delays an inspection response; API and graph/linked-chat smoke checks wrong and correct digests. No schema, route, dependency or paid service change.

### Phase 214-R — Require compatible same-ID package providers

A matching provider ID alone does not satisfy an imported package: the provider must also be enabled and match the required model tier and location. Otherwise the existing compatible candidates and explicit mapping controls are used; a dry run reports the blocking requirement and a live import without mapping is refused. Explicit mappings to enabled providers of another class remain possible, as before. This does not verify service reachability, keys, exact model identity, or freeze provider settings after import. The registered regression covers wrong tier, wrong location, disabled and matching providers; the API smoke exercises mapped graph and linked-chat execution against a local stand-in. No schema, route or dependency change.

### Phase 215-R — Validate provider requirement coverage in packages

Package inspection and import now require every provider reference found by the existing export/remap reference walker to have a declared requirement. A malformed provider array, missing ID or duplicate ID is refused before inspection or writes, even with a valid canonical digest. Existing exports already emit one entry per collected reference; explicit enabled-provider overrides remain supported. Extra unique requirements remain compatible. This does not verify caller-supplied tier/location facts, live provider availability, dynamic references not collected by the existing walker, or freeze resource revisions. Unit and registered API regression cover omitted and ambiguous requirements, followed by correct mapping and graph/linked-chat execution against a local stand-in. No schema, route, dependency or paid service change.

### Phase 216-R — Require complete credential and MCP connector manifests

The package requirement check now covers literal credential profile and MCP connector references as collected by the existing export/remap walker, in addition to model providers. Each group may be absent when no collected reference needs it; a group that is present must be an array of uniquely identified requirements. Missing declarations and duplicate or malformed entries fail validation before preview or import even when the digest has been recomputed. Extra unique declarations and existing explicit mapping and unresolved-resource behavior for complete manifests remain unchanged. Tests include Rust unit checks and a graph/linked-chat smoke with local HTTP and MCP stand-ins, verifying that remapped resource references are used and rejected inputs do not execute or write package workflows. This is not resource authentication, a guarantee of accurate declared type or transport, a global secret detector, or a transaction across imports. No schema, API, dependency or paid service change.

### Phase 217-R — Prevent implicit binding to incompatible package resources

A matching local credential ID is available only for the declared credential kind; a matching MCP connector ID must be enabled and match the declared transport. A collision with an incompatible, disabled or unverified local resource blocks apply until explicitly remapped. Explicit credential/connector mappings must be compatible (if an export did not record a type, explicit selection is permitted but never suggested automatically); absent IDs without a mapping keep their existing warnings. Provider mapping policy is unchanged. The existing package assistant shows compatible choices. This is a configuration fence, not authentication of the source manifest, a live service check, a revision fence, or a transaction across imports. Rust and HTTP/MCP local graph/linked-chat smoke registered. No schema, route, dependency or paid service change.

### Phase 218-R — Bound all merge_lists results while building them

Append now checks the total row count before cloning either list, previously bypassing the documented 10,000-row limit. All matching modes check the row count and exact serialized array bytes (including commas and brackets) before retaining each additional result. A result that cannot itself fit the existing 64 KiB payload budget fails with an explicit transform reason rather than building a large array before the final check. Valid results retain prior order, key equality, collision and missing-key behavior; complete step payloads still need to pass the existing payload validation. This does not add SQL mode, a general memory ceiling or a performance benchmark. Rust and graph/linked-chat smoke registered; no schema, dependency or service change.

### Phase 219-R — Hide credential-shaped object keys from passive catalog views

The upstream-field API now omits a payload field whose key itself matches the existing credential-value heuristic, including on the top level and nested object paths. An aggregate preview containing such a key anywhere in an object/array is masked. The explicit descendant walker already refused credential-shaped names; this closes the legacy and prefixed path gaps. Schema, Table and JSON use the same sanitized catalog, so no raw key, token or preview is emitted for those fields. Ordinary field references and existing sensitive-name masks remain. This is a heuristic (long opaque benign identifiers may be omitted), not general data-loss prevention or a raw-payload view. Rust unit and graph/linked-chat/browser smoke registered. No schema, dependency or service change.

### Phase 220-R — Opt-in structured input sample

The node input pane adds Sample beside Schema, Table and JSON catalog. Choose the latest trigger input or one saved upstream node; the new authenticated read route checks the workflow, node, workspace and ancestry before reading a single source. A pinned or recorded output is identified as such (recorded output may come from an earlier run); no data is shown for absent sources. The projection keeps safe strings, numbers, booleans, nulls, objects and arrays; omits credential-shaped keys, masks sensitive-name subtrees and credential-shaped or known sensitive workspace-variable text using existing heuristics. Bounds: 16 KiB encoded compact JSON, 128 visited values, depth six, 16 array items, 160 characters per string and 128 bytes per key; the response indicates detected masking and truncation. The sample is not fetched unless the tab is opened, and late responses cannot replace another source or editor context. Existing passive catalog does not carry samples. This is not unfiltered raw JSON, a live step input, an item table or a global secret detector; benign opaque identifiers may be omitted. Rust unit and API/browser/graph/linked-chat smoke cover safe types, source/workspace fencing and delayed responses. No schema, dependency or paid service change.


### Phase 221-R — Read-only record sample tables

The opt-in Sample tab can display each nonempty top-level array of objects as a table, using only the response already returned by the structured sample endpoint. JSON remains the default; changing display does not request another payload. Up to 12 distinct keys are shown, with a visible notice when some are omitted. Values retain their JSON representation, and absent fields are distinct from null. Mixed arrays remain in JSON; no editing, mapping from cells, unfiltered raw payload, live item stream or new data access. Source changes reset display to JSON. Rust projection and browser/graph/linked-chat regression registered. No schema, API, dependency or paid service change.


### Phase 222-R — Known sensitive variable values in passive catalogs

The passive field catalog now gathers nonempty values of sensitive-name or credential-shaped stored variables from the linked workspace using the same classification as expression previews. It omits payload-derived paths or tokens containing those literal values and masks matching leaf/aggregate previews before clipping, including nested values and keys. A non-sensitive variable preview that contains a known sensitive value is also masked. This addresses legacy values not recognizable by generic credential-shape checks; a short matching value can conservatively hide legitimate data. No global secret detector, historical purge or new data access; workflow/source identifiers are existing metadata, not arbitrary payload paths. Rust and real-server graph/linked-chat smoke register a historical fixture (not an actual credential). No schema, dependency or service change.


### Phase 223-R — Public workspace variable response boundary

The variable API now returns response-only views with a redacted flag. Sensitive-name or credential-shaped values and exact known sensitive workspace values in other rows are masked; corresponding descriptions are hidden, and matching or credential-shaped keys are masked. A row with an identity containing known sensitive or explicit credential-shaped material is omitted from list and refused by direct read. Internal variable bindings remain unchanged. New create/update requests reject known sensitive values and credential-shaped descriptions before storage. The Studio does not populate the edit form from a masked row; it can delete rows with safe identities, and the API allows an explicit safe replacement. A deleted legacy row's matching key/ID is masked in the new audit event. This does not sanitize past audit data, arbitrary workflow inputs, or package/bundle exports; nor does it detect all secrets or rewrite old values. Short known values can conservatively hide or refuse legitimate data; removing the last known source can leave other opaque historic copies unrecognized, so remove dependent copies before replacing or deleting the source. Rust and local server graph/linked-chat regression registered. No schema, dependency or service change.

### Phase 224-R — Workspace variable export boundary

Full workspace bundle exports refuse legacy sensitive variable rows. Package exports refuse sensitive selected variable dependencies but allow unrelated safe packages; both reject known literal sensitive variable values in nested JSON strings and object keys, including copied workflow content. The check runs before returning the export, never replaces values with placeholders, and returns a generic error without the value. It uses only known values from the selected workspace and the existing heuristic; it is not global secret discovery, a historical purge, or coverage of individual workflow exports. Short values can conservatively reject legitimate exports. Remove dependent copies before replacing or deleting legacy source rows. Rust and real-server graph/linked-chat smoke registered. No schema, dependency or service change.

### Phase 225-R — Individual workflow export boundary

Individual workflow bundles now use the same known-value inspection as Phase 224-R. The Rust export function shared by the API and CLI resolves the saved workflow workspace and checks the chosen revision before returning a bundle. Latest clean revisions still export; an earlier revision containing an exact known sensitive value is refused with a generic error. Other workspace values are not consulted. Existing credential-shape hygiene remains. No stored data is rewritten, no secret discovery across workspaces, no remediation of raw reads or chat exports, and no coverage of unknown copies after the last known source is deleted. Rust unit and API/CLI/graph/linked-chat smoke registered. No schema, dependency, or service change.

### Phase 226-R — Conversation export boundary

JSON transcript exports inspect the structured detail, including message text, titles, system prompts, trace and attachment metadata. Markdown inspects the actual rendered text, so a sensitive internal system prompt omitted from Markdown does not block that format. Both refuse known literal sensitive values from the session workspace with a generic error. Other workspaces are independent. No history mutation, masking of live chat reads, unknown credential discovery, or historical purge. Rust unit and graph/linked-chat export smoke registered. No schema, dependency, or service change.
