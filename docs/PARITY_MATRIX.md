# Parity matrix: Reddington against n8n, Cloudroom and Hermes Agent

Date: 2026-12-26.

This file lists, capability by capability, what Reddington has, has in part, or lacks compared with three other products. It is the checklist for choosing the next implementation phases. It is a reading of documentation and source code, not a test of the other products: nothing from them was run.

**Sources**

| Product | Source read | Licence |
| --- | --- | --- |
| Reddington | `consolidate/v0.1-editor` with Phase 52 (`src/run_limits.rs`, `src/release_gate.rs`), read on 2026-12-26. Docs first, then confirmed in `src/`, `web/`, `integrations/`, `studio/`. | Apache-2.0 |
| n8n | Docs `n8n-io/n8n-docs` commit `10be55e99d76e03522f83ffc954157ffccc6e935` (2026-12-24); code `n8n-io/n8n` commit `9afb6e50e2a942f10a6cd2a9fb1f402a9c0e50fd` (2026-12-26, `nodes-base` and `nodes-langchain` 3.8.0), listings and manifests only. | Sustainable Use License plus n8n Enterprise License (not open source) |
| Cloudroom | Shallow clone of `davidondrej/cloudroom`, commit `ee5d48a` (`ee5d48a48a3347e2b2286213b70b103feb4f4066` in its packed refs), 2026-12-25: `README.md`, `core/docs/`, `gui/docs/`, `skills/`, plugin descriptions in `gui/plugins/*/package.json`. | Apache-2.0 |
| Hermes Agent | `NousResearch/hermes-agent` commit `ce8adb94fa40ae36516894217f7359e12476a193` (2026-12-26), package 1.0.6: README, `SECURITY.md`, English docs. | MIT |

**Status legend**

| Status | Meaning |
| --- | --- |
| Has | Reddington does this; the Evidence column names the file that shows it. |
| Partial | Something real exists but covers less than the other product; the note says what is missing. |
| Missing | Searched and found nothing. Search terms are given where the absence is not obvious. |
| Not planned | Excluded by the owner or not reproducible in a self-hosted binary without recurring cost: a hosted cloud sold to others with credits and billing, automatic switch to another paid account, purely cosmetic items. |
| Unverified | Not established either way; the note says what was looked at. |

`[paid in n8n]` marks capabilities that n8n's docs tie to a paid plan or edition. Paths are relative to the repository root. A dash means there is no evidence to cite.

## Summary

| Product | Rows | Has | Partial | Missing | Not planned | Unverified |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| n8n | 92 | 19 | 58 | 12 | 3 | 0 |
| Cloudroom | 59 | 4 | 33 | 18 | 4 | 0 |
| Hermes Agent | 90 | 19 | 44 | 24 | 2 | 1 |
| Total | 241 | 42 | 135 | 54 | 9 | 1 |

Rows group related capabilities, so the counts weigh rows, not effort: one `Missing` row can be a desktop app and one `Has` row a single node. A `Has` row means the capability exists in Reddington, not that it was tested against the other product's behaviour.

## n8n

### 1. Editor and canvas

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Canvas editor, nodes panel, command bar and shortcuts | Has | `web/editor.js`, `web/node-palette.js`, `web/command-palette.js`, `web/n8n-shell.css` | Auto-Layout stands in for "Tidy up"; Phase 201-R bounds the long-name breadcrumb without truncating the underlying saved names |
| Node controls: run, pin, delete, rename, duplicate, copy, deactivate, select all | Partial | `web/n8n-shell.js`, `web/editor.js`, `src/workflow_disabled.rs`, `src/workflow_stop_after.rs` | Hover actions are run, pin, deactivate, delete; Phase 82: run and **Execute step** run up to that node (`stop_after`), the nodes after it do not run and earlier output is not reused; Phase 77: deactivate (`D`, schema 31, skipped by the run), duplicate (`Ctrl/Cmd+D`), copy and paste of one node, also across workflows; Phase 94: multi-select with modifier click, select all, group movement and undo; Phase 142 removes selected ordinary linear chains with confirmation and undo, exactly reconnecting the retained endpoints; Phase 164-R copies and pastes a bounded connected Set/Wait chain within one workspace without pins, with fresh IDs and one undo; Phase 165-R duplicates such a chain on a separate branch without replacing the clipboard; Phase 166-R selects node centers within a mouse Shift+drag rectangle on blank canvas; Phase 168-R removes observed pins from all copied nodes and refuses long provider-key-shaped clipboard configurations, normalizing accessed legacy entries; arbitrary group copy/duplication, arbitrary structural deletion and group-to-subworkflow not implemented; a copy is always connected; Phase 199-R: Fit accounts for visible canvas controls and measured node bounds in Canvas/Split, preserving minimum zoom and stored positions (`web/canvas-ergonomics.js`, `web/editor.js`) |
| Per-node settings: Retry On Fail, On Error, Always Output Data, Execute Once, notes | Partial | `src/workflow_resilience.rs`, `src/workflow_node_notes.rs`, `tests/studio_phase167_node_settings_smoke.py` | Phase 167 covers three of the five: retry up to five attempts with up to 5000 ms between two (n8n's ranges), `on_error` fail/continue/route_error, and a note on a node that can be shown on the canvas. Missing: Always Output Data and Execute Once have no equivalent, because a step carries one payload and not a list of items (the row "Item model with paired-item lineage"); the converter reports Execute Once and does not imitate it, and does not turn an n8n error output (`continueErrorOutput`) into an `error` branch: the converted node stops the run until one is drawn by hand |
| Sticky notes and canvas groups | Partial | `web/canvas-annotations.js`, `web/canvas-groups.js` | Notes: 4 fixed colours, plain text. Groups: not collapsible, no description |
| Auto-save drafts; publish and unpublish | Partial | `src/published_apps.rs`, `src/studio_triggers.rs` | Explicit save makes a revision; no auto-save (searched `autosave`), no draft/published split for triggers |
| Named versions `[paid in n8n]` and workflow history | Has | `src/workflow_versions.rs`, `web/workflow-history.js` | List, diff, restore, note per revision; no "clone to new workflow" |
| Workflow reviews before publish `[paid in n8n]` | Missing | — | The release gate checks tests, not a human review |
| Expressions, helper methods (JavaScript, Luxon, JMESPath) and the data mapping UI | Partial | `src/studio_expressions.rs`, `web/expression-picker.js` | Path templates (`{{input.x}}`, `{{vars.X}}`, `{{$node.id.field}}`, list positions, `{{$now}}`) with 38 fixed functions after a `\|` (Phase 62: text, list, number, date; Phase 83: `date_in` and `date_add` in a time zone, `src/expression_filters.rs`); Phase 105: binary arithmetic with numeric `input.path` as second operand; Phase 190-R: those numeric reference paths also refuse sensitive names before lookup (`src/expression_filters.rs`); Phase 184-R: signed integer division refuses the minimum value divided by -1 (`src/expression_filters.rs`), without claiming arbitrary precision; Phase 128: `if_equal` chooses between scalar literals using exact JSON equality; Phase 163-R: the comparison and either result can read a scalar `input.path` once, except sensitive key names; Phase 183-R: `replace`, `split` and `join` can also use bounded exact-string `input.path` arguments, with the same sensitive-name and credential-shape checks; Phase 185-R: scalar field fallback and exact integer field arguments for `default`, `truncate`, `slice` and `round`; Phase 188-R: exact input-field format, amount, unit and zone operands for `date`, `date_add` and `date_in` (`src/expression_filters.rs`); Phase 189-R: bounded exact dynamic key for `pluck`, excluding sensitive names (`src/expression_filters.rs`); Phase 191-R: strict boolean `bool_and`, `bool_or`, `bool_not` in bounded chains, including exact binary input references (`src/expression_filters.rs`); Phase 129: credential-shape checks on literals and intermediate values (`src/expression_filters.rs`, `src/studio_expressions.rs`); Phase 130: reject credential-shaped expression tokens on new revision writes (`src/sqlite.rs`, `src/workspace_vars.rs`); Phase 161-R: explicit `$node` references use only the present node map instead of same-named input fields; Phase 162-R: expression preview and upstream data mapping reject a mismatched workflow/workspace and infer the saved workflow's workspace when omitted; no JavaScript, arbitrary field expressions, or JMESPath; Phase 109: click or drag-to-insert tokens in the Map Data picker, Phase 192-R: the separate node input pane lists searchable explicit saved upstream/input/trigger tokens with click insertion and scoped catalog (`web/n8n-shell.js`); Phase 193-R: native drag from real input pane tokens onto supported visible mapping fields, with scoped custom drag guard (`web/n8n-shell.js`, `web/expression-picker.js`); Phase 194-R: bounded explicit nested object/index node paths with no new value previews (`src/studio_expressions.rs`); Phase 195-R: passive catalog masks opaque values under sensitive names and containing objects/arrays; Phase 219-R omits credential-shaped payload keys from passive paths and masks their aggregate previews; Phase 222-R also omits or masks exact known sensitive linked-workspace variable values in payload-derived paths and previews before clipping (`src/studio_expressions.rs`); Phase 196-R: functional bounded Table (click/drag reference buttons and masked field previews) and read-only JSON catalog, not the original item table/typed payload (`web/n8n-shell.js`, `web/n8n-shell.css`); Phase 220-R: opt-in structured redacted JSON sample of one saved upstream output or trigger input, preserving safe types within bounded projection (`src/studio_expressions.rs`, `src/studio_expressions_api.rs`, `web/n8n-shell.js`); Phase 221-R: read-only record tables for top-level object arrays in that same masked sample, at most 12 fields, with JSON fallback (web/n8n-shell.js); not raw payload or full item-stream table; Phase 197-R: inline preview fences late responses by field/template and workspace context (`web/n8n-shell.js`); Phase 198-R: Map Data preview also invalidates immediately during debounce and closes with editor/document transitions (`web/expression-picker.js`, `web/editor.js`) |
| Data pinning and mocking | Has | `src/workflow_pin.rs`, `web/node-pinning.js` | |
| Manual, partial and production executions | Partial | `web/n8n-shell.js`, `src/workflow_stop_after.rs` | Since Phase 82 "Execute step" runs up to that node (`stop_after`); earlier output is not reused, no dirty-node markers |
| Executions lists with filters | Partial | `src/studio_triggers.rs` | Filters: workspace, status, trigger type; Phase 160: applied by the database (they used to reach only the newest runs), plus workflow, start time (`started_after`, `started_before`) and pages (`before`), with the same controls in the run history drawer; Phase 176: one call replays up to 50 runs (`POST /api/runs/replay`), each on its own, and the drawer has **Replay failed runs shown**; none by custom data, no saved filters, no deleting of runs (one or many), and no replay of every run a filter matches beyond those listed |
| Retry a failed execution from saved state; debug it in the editor | Has | `src/studio_dlq.rs`, `src/run_timeline.rs` | Dead-letter replay from the failed node; replay scrubber with "Pin Step Output"  Phase 169-R preserves later operator dismissal/deletion when an admitted replay succeeds; settlement does not cancel the replay. Phase 172-R makes partial replay admission and restoration one transaction, before another worker can claim any step. Phase 173-R persists explicit DLQ replay lineage and reconciles successful replays after restart on worker completion or next DLQ read; preexisting unlinked replays are not reconstructed. Phase 174-R refuses partial restoration when the input, saved candidate prefix, workflow schema/mode, or failed node identity no longer matches; explicit full replay remains available. |
| Custom execution data, execution annotations, time saved | Missing | — | Searched `custom_data`, `time_saved` |
| Workflow settings (error workflow, timezone, save options, timeout, order) | Partial | `src/model.rs`, `src/run_limits.rs`, `src/workflow_zone.rs`, `src/workflow_run_keep.rs`, `tests/studio_phase168_workflow_time_zone_smoke.py` | Error workflow and run ceilings; Phase 108: `run_keep` per workflow, minutes a run keeps its data after success and after failure (the run stays listed); Phase 103: a time ceiling per workflow (`limits.max_seconds`) and for every run; Phase 168: one `time_zone` per workflow (`src/workflow_zone.rs`) that its schedules, `$now`/`$today` and its date steps follow where they name none; execution order has nothing to switch (there is one order); Phase 180: a count of runs that keep their data, per workflow and outcome (`run_keep.success_count`, `run_keep.failure_count`); keep times and counts are per outcome with one minute or one run as the least, and there is no setting for runs started by hand |
| Tags, folders, favorites; convert selection to sub-workflow; canvas-only mode | Missing | — | Searched `folder`, `favorite`; tags exist only on prompts, skills, knowledge |
| Templates; JSON export/import; import from URL | Partial | `src/workflow_resilience_api.rs`, `web/workflow-templates.js` | Built-in gallery and file export/import; Phase 90 research templates fetch the supplied URL and call the configured router (`src/workflow_web_extract.rs`, `src/workflow_data_table.rs`); Phase 165: a workflow document fetched from an address to read before importing (`POST /api/workflows/fetch-url`, the same host policy as `web_extract`, 256 KiB, no credential); no custom library, no import in one step, no address behind a sign-in |
| Packages for moving workflows between instances | Has | `src/studio_packages.rs`, `src/workspace_tables.rs` | `.reddington.json`, hash-checked, providers remapped on import; new table definitions and aggregate capacity rehearsed before writes (Phase 89); Phase 212-R preserves pasted/file JSON and refuses duplicate object keys before inspect/import/hash validation (`src/studio_packages_api.rs`, `web/integrations-hub.js`); Phase 213-R invalidates reviewed mappings when the package source changes and binds Studio import to the inspected digest; Phase 214-R refuses implicit same-ID mapping to a disabled or wrong-tier/location provider; Phase 215-R checks provider manifest coverage and unique IDs against the existing reference walker; Phase 216-R extends the same check to credential profiles and MCP connectors; Phase 217-R fences implicit same-ID credential/connector binding to compatible declared type/transport and enabled connectors (`src/studio_packages.rs`); not transactional |
| AI Workflow Builder | Has | `src/workflow_generate.rs` | Replace or patch from a prompt; offline planner as fallback |
| n8n Assistant (edits, tests, troubleshoots) and self-healing workflows | Partial | `src/workflow_generate.rs` | Generation only; nothing runs tests or proposes fixes for failed runs |
| Ask n8n AI `[cloud]` | Not planned | — | Cloud-only and no longer developed |
| Insights | Has | `src/studio_analytics.rs` | Runs, failures, durations, cost |

### 2. Flow logic and core nodes

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Manual, Schedule and Webhook triggers; error workflow | Has | `src/studio_triggers.rs`, `src/studio_dlq.rs` | `error_workflow_id` with a recursion guard |
| Form Trigger and n8n Form (hosted multi-step forms) | Partial | `src/published_apps.rs`, `src/workflow_human_input.rs` | Form app and in-run form (text, textarea, select, boolean; Phase 174: number, date, e-mail, and the published form draws date, e-mail and select fields); Phase 174: the converter turns a Wait on a form and a Form page into `human_input` nodes; an in-run form is answered in the Studio, not on a public page; no multi-step published form, no file or password field, no time of day |
| Chat Trigger (hosted and embeddable chat) | Partial | `src/published_apps_api.rs`, `web/app-runner.js` | Hosted `/app/{slug}` chat, which since Phase 169 shows the answer while it is written (when the workflow ends in one `llm` node); Phase 202-R: token-protected chat takes up to four small UTF-8 text attachments in the same invocation; no anonymous/binary attachments, embeddable widget or chat history kept by the server for the page |
| Other triggers: IMAP, RSS, SSE, Local File, instance events | Missing | — | Searched `imap`, `rss` |
| If, Switch, Loop Over Items, Execute Sub-workflow | Has | `src/workflow_conditions.rs`, `src/workflow_switch.rs`, `src/workflow_loop.rs`, `src/workflow_subworkflow.rs` | Loop capped at 100 items; child runs up to depth 8. If: 15 comparisons and AND / OR over up to 16 tests since Phase 80 (whole numbers, no regular expressions, no nested groups) |
| Merge (append, combine, SQL) and Wait (time, webhook, form) | Partial | `src/workflow_join.rs`, `src/workflow_transform.rs`, `src/workflow_wait.rs` | Named fan-in of branches; Phase 59: `merge_lists` on two lists in one payload (append, combine, enrich, keep matches, keep non-matches; Phase 218-R enforces the 10,000-row and 64 KiB joined-array limits during construction), no SQL mode; timed wait up to 24 h; a wait for a form is the `human_input` node (Phase 174: an n8n Wait on a form is converted into one); Phase 175: a wait is ended early by `POST /api/runs/{id}/waits/{node_id}/resume`, which hands its body on, and an n8n Wait on a webhook is converted into one; that call takes an editor's key: there is no resume address with a token of its own, no wait without an end, and the wait's response settings are not carried |
| Compare Datasets, Stop And Error, Respond to Webhook | Partial | `src/workflow_transform.rs`, `src/webhook_response.rs` | As `transform` operations: `compare_lists` (Phase 59), `stop_error` with a message and `respond` with status, headers, JSON, text, a page without scripts or a redirect (Phase 60). No binary file or JWT response, no error object |
| Data transformation nodes (21) | Partial | `src/workflow_transform.rs` | set, pick, rename, template, filter, merge; Phase 57 (schema 27): sort, limit, dedupe (remove duplicates), summarize (also covers aggregate) and split out, on a list inside the step's one payload (64 KiB), not on a stream of items; Phase 59 (schema 28): date and time (fixed offsets; zone names since Phase 79, calendar month/year differences in named zones since Phase 108), hash and HMAC with SHA-2 (no MD5/SHA-1), base64/hex/URL encodings, uuid; no JWT, HTML, XML, private-key signing |
| File nodes (convert, extract, disk, compression, image edit, FTP) | Partial | `src/workflow_media.rs`, `src/workspace_files.rs` | Text/table extraction and header-checked raster attachment preparation from vault files (10 MB); inline media test extraction without storing a file (Phase 93); no full image decoder or inference in the media step |
| HTTP Request | Partial | `src/workflow_http.rs`, `src/curl_import.rs` | 5 methods, JSON or text body; Phase 101: "Import cURL" fills the node from a pasted command and leaves its credentials out by name; Phase 104 (`src/http_pagination.rs`): pagination by page number, offset, cursor, next address or `Link` header, one list of items in the step's output; Phase 154: `body_form` (urlencoded, values encoded after templating) and `body_multipart` (texts and File Vault files of the workflow's workspace, up to 4 files and 10 MiB); Phase 155: `response_file` keeps a download (up to 10 MiB) as a File Vault file and hands on its `file_id`; Phase 148 prepares runtime URLs, headers, bodies and parts in their own run scope; no batching, OAuth1, no paging by a value in the body |
| Send Email node | Partial | `src/notify_email.rs`, `src/notify_receipts.rs`, `integrations/smtp_send.py` | Phase 158: the notify node's `email` channel sends plain text over SMTP (TLS or STARTTLS, account from an environment variable). A message whose answer was lost is not sent again by a retry or a restart; a person settles it. Phase 171: Cc, Bcc and Reply-To (ten addresses in all), and the converter turns n8n's `emailSend` node into such a node, as a dry run (`src/n8n_convert.rs`). No HTML, attachments, display names or OAuth2; no "send and wait"; not checked against a real mail server |
| GraphQL, RSS Read, SSH, Git, LDAP, Execute Command nodes | Missing | — | Searched `ldap`, `graphql`; agents have `shell_run` and, since Phase 54, `compute_run` over SSH, but there is no node for any of these |
| Code node (JavaScript and Python, per-item mode) | Partial | `src/workflow_code.rs` | Python only, 7 allowed imports, 5 s cap |
| Webhook and Schedule options | Partial | `src/studio_triggers_api.rs`, `src/workflow_schedule.rs` | Webhook: 5 methods, shared-secret or bearer; Phase 60: answers when the run ends, at once, or from a `respond` step; Phase 76 (`src/webhook_options.rs`): Basic and JWT (HS256) sign-in, allowed addresses, allowed browser origins with preflight, raw text body; Phase 153 (`src/webhook_listen.rs`): a test URL that takes one call while an editor listens, also on a paused trigger, and shows what arrived; Phase 156 (`src/webhook_files.rs`): a form with files or a body that is one file, stored in the File Vault (needs a secret or an address list; 4 files of 10 MiB a call); Phase 164: callers that sign the body (`auth: signature`, HMAC-SHA256 as hex or base64 in `X-Hub-Signature-256` or a named header); Phase 166: a time signed with the body in Stripe's or Slack's form (`signature_time`), refused more than five minutes from the server's clock; no other timestamped scheme, no delivery id remembered; no JWT signed with a key pair, no anonymous uploads. Schedule: 5-field cron with lists and ranges (Phase 61); Phase 78: month and weekday names, `@hourly` to `@yearly`, and a time zone before a cron line (`TZ=America/Sao_Paulo`, read from the system's zone database, or a fixed offset), following the clock through daylight-time changes; no seconds field |
| Node versioning | Partial | `src/model.rs` | One `schema_version` (1–26) per workflow, not per node |
| Custom API calls with a stored credential; risky nodes off by default | Has | `src/credential_profiles.rs`, `src/agent_tools.rs` | Shell and stdio MCP need explicit env flags |

### 3. Triggers and execution model

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Polling and persistent-connection triggers; auto-unpublish after crashes; multi-main high availability and S3/Azure storage `[paid in n8n]` | Missing | — | |
| Queue mode (Redis, workers, PostgreSQL) | Partial | `src/queue_workers.rs` | Worker pool and `reddington worker` processes over one SQLite file; one host |
| Worker concurrency; durable scheduler | Has | `src/queue_workers.rs`, `src/workflow_schedule.rs` | `REDDINGTON_WORKERS` 1–16; misfire policy skip or coalesce |
| Timeouts; choice of saved executions; pruning | Partial | `src/run_cli.rs`, `src/history_retention.rs` | Per-node timeouts and CLI `--timeout`; Phase 108: a workflow chooses how long its successful and its failed runs keep their data (`run_keep`); Phase 103: workflow timeout as `limits.max_seconds` (`src/run_limits.rs`), waits included; keep times for chat, traces, audit; Phase 100: `REDDINGTON_RETAIN_RUN_DAYS` removes the input and outputs of ended runs past their age (`src/run_expiry.rs`; the run stays listed, off by default); Phase 105: `REDDINGTON_RETAIN_RUN_COUNT` does the same for runs over a count of the newest; Phase 180: a count per workflow and outcome (`run_keep.success_count`, `run_keep.failure_count`, `src/workflow_run_keep.rs`, `tests/studio_phase180_run_keep_count_smoke.py`): the newest runs of the workflow that ended that way, that many, keep their content; no "do not save" (a run is always listed, and one minute or one run is the least a workflow can ask for), no setting for runs started by hand |
| Streaming responses | Partial | `src/token_streams.rs`, `src/answer_stream.rs`, `src/published_apps_api.rs`, `tests/studio_phase169_published_stream_smoke.py` | SSE in Studio and chat; `stream: true` on the OpenAI-compatible endpoints (Phases 102 and 151); Phase 169: `POST /api/run/{slug}` with `Accept: text/event-stream` and a webhook with `response_mode: "stream"` answer as server-sent events. Text is sent while it is written only when the workflow ends in one `llm` node; an `agent` node's answer, and every other shape, arrives in one piece when the run ends, and no step or tool events are streamed to the caller |
| Task runners (isolated code execution) | Partial | `studio/code_sandbox.py` | AST-checked Python child with a timeout; not an OS sandbox |
| Execution limits per period `[paid in n8n]` | Partial | `src/run_limits.rs`, `src/studio_budget.rs` | Per-run ceilings are enforced; Phase 162: a workspace's monthly limit can be set to stop model calls (`enforce`, off by default), held against what its workflows' steps spent in the calendar month, whenever their runs began; it limits model spend, not the number of executions, and does not cover chat, Arena or harness sessions |
| Redaction of execution data `[paid in n8n]` | Partial | `src/workflow_guardrail.rs` | Secret patterns are redacted; no switch that hides all input/output |

### 4. AI features

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| AI Agent node; Model Selector | Has | `src/agent_runtime.rs`, `src/workflow_router.rs` | Tool loop, structured output, streaming; router with fallback chain; Phase 149 scopes router prompt expressions to their executing run; Phase 156-R scopes agent and compare prompts and prevents reinterpreting input text as a new template (`src/agent_profiles.rs`, `src/workflow_compare.rs`); Phase 158-R scopes direct LLM templates to their executing run and keeps prompt-path/media data literal (`src/workflow_model.rs`) |
| Chains and task nodes (Q&A, summarize, extract, classify) | Partial | `src/workflow_model.rs`, `src/workflow_output_schema.rs` | Built from `llm` + `output_schema` + `knowledge`; no dedicated nodes |
| Chat model providers (21 native) | Partial | `src/model_providers.rs` | llama.cpp, any OpenAI-compatible endpoint, ACP; no native Anthropic, Gemini, Bedrock, Vertex |
| Vendor action nodes (image, audio, files) | Missing | — | |
| Memory sub-nodes (window, Postgres, Redis, others) | Partial | `src/agent_memory.rs`, `src/studio_chat.rs` | SQLite only |
| Vector stores, embeddings, retrievers, reranker | Partial | `src/workspace_knowledge.rs`, `src/memory_embeddings.rs` | Knowledge base is BM25 text search; one local embedding model serves private profile notes only; Phase 159-R preserves received document content literally unless a content template is explicitly configured (`src/workflow_knowledge.rs`) |
| Agent tool sub-nodes | Partial | `src/agent_tools.rs` | Native allow-listed tools plus MCP; Phase 96 adds bounded arithmetic `calculator` (`src/agent_calculator.rs`), also for linked workflow chat; Phase 97 imports the enabled Calculator attachment as an allow-listed native agent tool (`src/n8n_convert_ai.rs`); Phase 133 adds bounded literal search within one text file; no workflow-as-tool, general web search or automatic sub-agent delegation |
| Tool approval and send-and-wait through chat apps | Partial | `src/approvals_inbox.rs` | In-app Approvals Inbox per node; nothing over Slack, Telegram or e-mail |
| Guardrails node | Partial | `src/workflow_guardrail.rs` | PII, secrets, keywords, custom regex; no jailbreak, NSFW or topical checks |
| MCP client (node, agent tool, registry) | Partial | `src/workflow_mcp_tool.rs`, `src/mcp_connectors.rs` | stdio and streamable HTTP with bearer; Phase 203-R (`integrations/mcp_call.py`) cleans the peer's same process group on normal close and timeout, including descendants that ignore TERM; Phase 204-R enforces the same deadline on nonblocking stdio writes, so a peer that stops reading can be cleaned by the helper; Phase 205-R (`integrations/mcp_stdio_guard.py`) also kills that group on helper SIGKILL while the guardian remains intact; no guarantee if the guardian is killed or a process leaves its group. No automatic OAuth client registration; presets not verified. The older `mcp_pure` v2 preview is intentionally fixture-only (ADR 0006), not a general connector; Phase 187-R restores the authenticated owner-only pinned catalog and fixture preview UI in Explorer (`web/editor.js`, `web/visual-explorer.js`) |
| MCP server (per workflow, instance, custom bundles) | Partial | `src/mcp_server.rs`, `src/mcp_server_api.rs` | Phase 150: published workflows as tools over Streamable HTTP, one endpoint per workspace (`/mcp`) and one per publication (`/mcp/{slug}`); tools only, plain JSON answers, no stream, no OAuth, no custom bundles of tools |
| Standalone agents with budgets, skills, collections, versions | Partial | `src/agent_profiles.rs`, `src/skill_registry.rs` | Profiles with routines, goals, memory, skills; Phase 99 checks actual profile-default routing configuration in the shared explorer (`src/agent_profiles.rs`, `src/agent_profiles_api.rs`, `web/visual-explorer.js`); no remote verification, no draft/published versions, no sub-agents, no per-agent budget |
| Agent channels | Partial | `src/channel_gateways.rs` | Telegram, Slack, WhatsApp (Evolution), Discord relay; text only; never run against the real services |
| Chat Hub | Has | `src/studio_chat.rs`, `web/cloudroom-chat.js` | Threads, direct-model and workflow modes; Phase 144 requires a workflow link to match the chat workspace at create, update, fork and execution admission; no chat-only role |
| Apps built on workflows | Partial | `src/published_apps.rs` | Chat or form runner page; no dashboards or trackers |
| Evaluations | Partial | `src/eval_suites.rs`, `src/workflow_tests.rs` | Rule assertions; Phase 107 opt-in grouped regex with alternatives, bounded state-set matcher and explicit incomplete result (`src/eval_grouped_regex.rs`); no model-judged metrics, no datasets from tables |
| Gateway credits `[cloud]` | Not planned | — | Paid hosted service |
| LangSmith tracing | Missing | — | Searched `langsmith`, `langfuse` |
| Self-hosted AI starter kit | Has | `docker-compose.yml` | Compose with an optional Ollama profile |

### 5. Credentials and security

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Credential types (324 documented) | Partial | `src/integrations_hub.rs` | 36 header/base-URL templates, none verified against the vendor; configuration check explicitly reports no remote authentication (Phase 91, `src/credential_profiles.rs`) |
| Encrypted credential store, secrets entered in the product | Partial | `src/credential_profiles.rs`, `src/workspace_vars.rs` | Configured credentials store env-var names; Phase 167-R refuses long provider-key-shaped literals on new workflow revisions; Phase 181-R extends the same narrow fence to new run input (nested keys and values) and raw run idempotency keys (`src/sqlite.rs`, `src/workspace_vars.rs`); native schedule creation refuses matching keys, and due historical matches are skipped without admitting a run (`src/workflow_schedule.rs`); no generic detection of all input or historical secrets; no in-product credential entry; encryption at rest is open (`docs/OPERATIONAL_PROTECTION.md` §7) |
| OAuth1 and OAuth2 | Partial | `src/oauth_connections.rs` | OAuth2 code+PKCE, client credentials, refresh; tokens in memory only; no OAuth1 |
| User management (owner setup, e-mail invitations) | Partial | `src/identity.rs` | Members created with a CLI-issued token; no invitations |
| Instance roles | Has | `src/access_roles.rs` | owner, editor, viewer; no custom roles |
| Projects, project roles, sharing `[paid in n8n]` | Partial | `src/studio_workspaces.rs` | Workspaces isolate resources; roles are per instance, not per workspace or workflow |
| 2FA, SSO (SAML, OIDC, LDAP), SCIM, secret vaults, end-user credentials, security and node policies, log streaming (mostly `[paid in n8n]`) | Missing | — | Searched `totp`, `saml`, `oidc`, `scim`, `syslog`; the audit log (`src/studio_audit.rs`) exports CSV/JSON only |
| Security audit reports | Partial | `src/studio_system.rs`, `src/workflow_preflight.rs` | Self-check and preflight (Phase 85: rejects ACP workflow provider references and checks nested loop-router defaults and rules); no risk reports |
| SSRF protection and hardening switches | Has | `src/workflow_http.rs`, `src/workflow_web_extract.rs` | Private hosts refused unless allowed |

### 6. Data

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Item model with paired-item lineage | Partial | `src/model.rs` | One JSON payload per step; no item arrays or lineage |
| Data tables | Has | `src/workspace_tables.rs`, `src/workflow_data_table.rs` | CSV export; no CSV import found; Phase 157-R scopes runtime record and filter expressions to their executing run |
| Custom variables `[paid in n8n]` | Has | `src/workspace_vars.rs` | |
| Workflow static data | Partial | `src/workflow_cache.rs` | `cache` and `data_table` nodes persist between runs; Phase 92 inspector previews roll back SQL effects (`src/node_preview.rs`); Phase 135 resolves cache trigger aliases in one pass; Phase 136 guards serialized cache values and masks credential-shaped historical cache entries; Phase 147 uses only the executing run for cache expressions (`src/workflow_cache.rs`); no in-code API |

### 7. Integrations

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| App integration nodes (about 430 registered) | Partial | `src/integrations_hub.rs` | No native app nodes. Apps are reached through `http` + credential templates, about 18 MCP presets, OpenAPI/Swagger/Postman import and plugin manifests; Phase 182-R accepts literal `*`/`&` in supported YAML block descriptions and caps block nesting (`src/integrations_hub.rs`); Phase 206-R refuses duplicate keys in a parsed YAML mapping (`src/integrations_hub.rs`) before preview or save; Phase 210-R rejects duplicate JSON object keys in raw API envelopes, JSON spec text and fetched spec text before conversion to a Value (`src/integrations_hub.rs`, `integrations/http_request.py`); still a limited YAML subset, not a general YAML parser |
| Database and queue nodes (Postgres, MySQL, MongoDB, Redis, Kafka, MQTT) | Partial | `src/integrations_hub.rs` | Unverified MCP presets for Postgres, MySQL, Supabase; no node, no queues |
| App trigger nodes (105) | Partial | `src/channel_gateways.rs`, `src/studio_triggers.rs` | Generic webhook plus inbound Telegram, Slack, WhatsApp |
| Community nodes, custom node SDK, private nodes | Partial | `src/integrations_hub.rs` | Declarative JSON plugins (HTTP, MCP, script); no registry, no code nodes, WASM refused |
| Workflow SDK (workflows as code) | Missing | — | Workflow JSON only |

### 8. Deployment and operations

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| n8n Cloud hosting and console `[cloud]` | Not planned | — | |
| Self-host install options and cloud guides | Partial | `Dockerfile`, `docker-compose.yml` | cargo, Docker, Compose; no Helm chart, install script, Terraform |
| Databases (SQLite, PostgreSQL); configuration (env vars, config file, `_FILE` secrets) | Partial | `src/sqlite.rs`, `.env.example` | SQLite only on this branch; environment variables only |
| Server CLI | Partial | `src/run_cli.rs`, `src/admin_cli.rs`, `src/main.rs` | `run`, `worker`, `backup`, `auth-entry`, `api-key`; Phase 161: `export` (one workflow or all, to files), `import` (new workflows, or `--replace` as the next revision) and `audit` (the log as JSON or CSV); no credential export/import (there is nothing to export: only variable names are stored), no user reset, no licence or community-package commands, no import of a folder by name |
| Public REST API with scoped keys, idempotency, playground; remote CLI | Partial | `src/main.rs`, `src/identity.rs` | REST API behind optional sessions; Phase 107: API keys with a role (editor or viewer) and an optional end, made on the server's machine; Phase 152: `GET /api/openapi.json`, an OpenAPI 3.1 document of 24 operations (workflows, runs, publications, published endpoints), checked against a running server in CI; Phase 163: `Idempotency-Key` on `POST /api/run/{slug}` (a request sent again is the run of the first) and as a header on `POST /api/runs`; Phase 170: the same on `/v1/chat/completions` and `/v1/responses`; not on the MCP endpoints, chat or Arena; no scope per resource, no playground, the Studio's own routes are not in the document, no remote CLI |
| Backups | Has | `src/backup.rs` | `reddington backup <destination>` |
| Environments and Git source control `[paid in n8n]` | Partial | `src/studio_packages.rs`, `src/workspace_bundle.rs` | File-based packages and bundles; no Git push/pull |
| Embedding (OEM, iframe sign-in) | Missing | — | |
| Monitoring, logging levels, OpenTelemetry | Partial | `src/studio_system.rs` | `/healthz` and `/api/system/health`; Phase 106: `/api/system/metrics` in the Prometheus text format (`src/metrics.rs`), without labels per workflow; Phase 126: independent run-time watchdog checks with incomplete-pass health/counter diagnostics; no log levels or tracing (searched `otlp`) |
| Released versions and update path | Missing | — | `CHANGELOG.md`: 0.1.0, nothing released; needs owner approval |

## Cloudroom

### 1. Core runtime and sessions

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Runs coding harnesses as their own CLIs (Claude Code, Codex, Pi, OpenCode, Cursor, others) | Partial | `src/harness.rs`, `src/harness_api.rs` | Phase 56: any ACP harness the operator defines runs as a chat thread, streaming, with tool pills and permission cards. Only a stand-in was run: no real harness was installed, and none ships in the image. Phase 114: ACP reservation before adding user message (`src/studio_chat_api.rs`, `tests/studio_phase114_harness_admission_smoke.py`); Phase 121: operator-defined turn duration also bounds negotiation, and protocol writes have a bounded deadline (`src/harness.rs`); Phase 125: optional durable cumulative protocol-time reservations by thread (`src/harness_time.rs`), not measured tokens, cost, or total sandbox wall time; Phase 209-R (`src/harness_api.rs`) preserves partial evidence but fails the turn and clears native session resumption on unconfirmed sandbox cleanup |
| Isolated sandbox per session (own Linux user, cgroup) | Partial | `src/sandbox.rs`, `src/harness_api.rs` | A sandbox per run for the agent's tools and per chat thread for its harness: own folder, own Linux user and namespaces where the server is root. Phases 208-R/209-R report uncertain visible UID cleanup as failure in sandbox shell and ACP chat (`src/sandbox.rs`, `src/agent_runtime.rs`, `src/harness_api.rs`). No cgroup (memory, CPU share) |
| Git branch and worktree per session; setup and teardown scripts | Partial | `src/harness_git.rs`, `src/harness_api.rs`, `tests/studio_phase113_git_threads_smoke.py` | Phase 113: opt-in operator-approved local Git bundle and pinned SHA, independent repository and branch per ACP thread, no shared worktree metadata; real Git with a stand-in peer only; no remote sync, setup/teardown scripts or real harness verification |
| Recording of each harness's native session (journal, snapshots) | Partial | `src/studio_chat.rs`, `src/harness.rs`, `src/harness_turns.rs` | The thread stores the reply and its tool calls, and the harness reopens its own session (`session/load`); Phase 115 adds durable ACP attempt receipts and interrupted-state recovery; Phase 116 keeps opted-in turns running after browser disconnect, with pending permissions and final transcript available on return; Phase 117 provides a bounded active event window; Phase 120 (`src/harness_event_archive.rs`) persists the available terminal event metadata suffix, without event text or native snapshots; still no durable native-history journal, live-crash event recovery or snapshots |
| Teleport of a running session between computer and cloud | Missing | — | Reddington prepares target handoff metadata (`src/session_checkpoints.rs`); Phase 86 (`src/workflow_checkpoint_resume.rs`) continues a deliberately stopped linear workflow locally on its pinned revision, not a running harness or provider transfer |
| Live event stream that resumes by sequence | Partial | `src/studio_live_api.rs`, `src/studio_chat_api.rs` | Live API SSE supports `Last-Event-ID`; Phase 116: opted-in ACP turns can outlive a browser connection; Phase 117: `src/harness_api.rs` exposes a bounded in-memory sequence window and gap for the matching active turn, with live text preview in `web/cloudroom-chat.js`; no live text replay after settlement or restart; Phase 120 stores bounded, read-only terminal event metadata only |
| Prompt queue while busy (edit, reorder, cancel) and steering a running turn | Partial | `src/harness_queue.rs`, `src/harness_queue_drafts.rs`, `src/studio_chat_api.rs`, `web/cloudroom-chat.js` | Phase 118: bounded process-local FIFO for opted-in background ACP turns; actual admission, pending cancellation and origin revocation, no overtaking; Phase 119: original actor can edit waiting text, owners reorder waiting items and editors reorder adjacent own items; Phase 123 fences the exact queued provider snapshot and refuses configuration changes before admission; Phase 124 persists waiting prompt drafts and allows the original actor to reauthorize after restart, with atomic admission/consumption; never restores login authority or steers a running turn |
| Interrupt a turn | Has | `src/token_streams.rs` | Stream cancel and run cancel stop the model call |
| Idle sleep, wake and crash recovery of agent processes | Partial | `src/queue_workers.rs` | Steps of dead workers are reclaimed; no long-lived agent process to resume |
| Compact, rewind, fork | Partial | `src/studio_chat.rs`, `src/harness_compaction.rs`, `src/harness_api.rs` | Fork from a message; Phase 122: reviewed thread summary, optionally drafted by an explicitly selected local model, anchors earlier messages and starts a fresh ACP session while keeping full transcript and sandbox; no native in-place compaction, automatic compaction or rewind |
| Child threads started by an agent, parent notified | Partial | `src/studio_chat.rs`, `src/harness_api.rs`, `web/cloudroom-chat.js`, `src/workflow_crew.rs` | People can create bounded independent ACP children, inspect their status on demand, and explicitly send one prompt to 1–8 selected children with independent admission receipts (Phase 137); no agent spawn or parent notification |
| Side chat on a copy of the conversation | Has | `src/side_chat.rs` | |
| Attachments (files to 100 MiB, chunked) | Partial | `src/workspace_files.rs` | 10 MB per file, single upload |
| Model, reasoning effort and speed tier per session | Partial | `src/studio_chat.rs` | Provider and model per thread; no effort or tier (searched `reasoning`) |
| Harness sign-in on the server; several subscription accounts | Missing | — | Providers use API-key env names; no subscription logins |
| Continue on another signed-in account at a plan limit | Not planned | — | Excluded by the owner |
| Command Guard and disk safety | Missing | — | No command blocklist (searched `rm -rf`, `mkfs`) and no disk check (searched `statvfs`, `disk`) |
| Localhost previews through a tunnel | Missing | — | |
| Dashboard and diagnostics | Partial | `src/studio_system.rs`, `src/ops_guard.rs` | Queue, workers and guard counters; no CPU/memory sampling, no diagnostics file |
| HTTP API for every feature, bearer token, request-ID idempotency | Partial | `src/main.rs`, `src/identity.rs` | REST with optional sign-in; idempotency keys on `POST /api/runs` (body field, and since Phase 163 the `Idempotency-Key` header), on published `POST /api/run/{slug}` (Phase 163), on `/v1/chat/completions` and `/v1/responses` (Phase 170) and on signed webhook deliveries; not on chat, Arena, the MCP endpoints or any other write |
| Self-host installer, service unit, upgrade with rollback | Partial | `Dockerfile`, `docker-compose.yml` | Docker only |
| Skills, settings and login sync between computer and cloud | Missing | — | |
| Hosted cloud and Cloud Credits | Not planned | — | A hosted service for other people (accounts, credits, billing) is deferred by the owner until they decide to sell one. Per-session sandboxes on the owner's own server are the row "Isolated sandbox per session" above |

### 2. Desktop app and devices

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Desktop app (macOS, Linux, Windows, self-updating) | Missing | — | Browser Studio only (searched `electron`, `tauri`) |
| Phone access (PWA through the Connect relay) | Missing | — | No relay, no PWA manifest |
| Execution machines (enroll hosts, SSH machines, other Macs) | Partial | `src/compute.rs`, `src/compute_api.rs` | Phase 54: a machine is registered with a pinned host key and agents run commands, jobs and file transfers on it inside a session a person opens. Phase 140 bounds local transfer reads/writes and refuses multiply linked/special-mode local files (`src/agent_runtime.rs`). It is not a worker: whole sessions or harnesses do not move there, and extra workers must still share one SQLite file |
| Thread splits (up to 8 panes) | Partial | `web/studio-views.js`, `web/n8n-shell.js` | Canvas, Split and Chat views; Phase 200-R closes the primary rail overlay on view transitions without deleting thread drafts or closing independently opened managers. No eight-pane thread split |
| Message editing (replace a message and later turns) | Missing | — | Fork is the nearest |
| Automatic thread naming and purpose line | Partial | `src/studio_chat.rs` | Title is the first 48 characters of the first message; no model naming, no purpose |
| Custom keyboard shortcuts; themes and theme preview | Missing | — | Fixed shortcuts, one dark theme. Themes are cosmetic: the owner may reclassify |
| Custom ACP agents and custom models | Partial | `src/model_providers.rs` | Any OpenAI-compatible model can be registered; ACP as above |
| Agent instruction files (AGENTS.md); custom-instructions | Partial | `src/studio_chat.rs`, `src/agent_profiles.rs` | Persona per thread, prompt per agent profile; no instruction files |
| Skills as SKILL.md folders (user, project, plugin tiers) | Partial | `src/skill_registry.rs` | Own skill records with versions; Phase 106 records explicit enable/disable atomically (`src/agent_memory.rs`, `src/skill_registry.rs`); Phase 110: portable text-only SKILL.md import/export in `src/skill_markdown.rs`; Phase 170-R records restored content and its history atomically, preserving activation in the write transaction; Phase 171-R commits recorded Studio and agent creates/edits with their history transaction; agent edits preserve activation; no folder, project or plugin tiers |
| Plugin system (about 50 plugins with app and server code) | Partial | `src/integrations_hub.rs` | Declarative JSON manifests only |
| CLI (`room-cli`: threads, machines, previews, storage) | Partial | `src/run_cli.rs` | `reddington run`, `worker`, `backup`, `auth-entry` |

### 3. Plugins

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| ask-user-question | Partial | `src/workflow_human_input.rs` | Form node on the canvas; an agent cannot ask mid-turn |
| automations (Loops on a schedule or webhook, with review) and create-loop | Has | `src/workspace_routines.rs`, `src/studio_triggers.rs` | Runs workflows, not harness threads; the generator can set a schedule trigger from a prompt. Phase 87 routine history distinguishes actual memory reads from confirmed mutations; Phase 98 rejects mismatched workflow-level modes for pinned revisions before admission; Phase 145 matches routine and workflow workspaces before create, update, plan and dispatch; Phase 180-R also rejects mismatches for latest-revision routines, without silently changing the workflow |
| auto-compact, director, drafts, scheduled-send | Missing | — | |
| computer-use | Missing | — | |
| File panes: monaco-editor, pdf-preview, editor-3d, video-review, inline-vis | Missing | — | Code node has a plain text editor |
| github and repo-sync | Missing | — | Only an unverified GitHub MCP preset |
| gpu | Partial | `src/compute.rs`, `src/compute_rental.rs`, `tests/studio_phase54_ssh_compute_smoke.py`, `tests/studio_phase55_gpu_rental_smoke.py` | Phase 54: a machine the owner already has, over SSH (time-boxed sessions a person opens, jobs stopped at the end). Phase 55: an instance rented on the owner's own provider account, described as three HTTP calls (key by env name, price card a person approves, per-session and monthly ceilings, destroyed when the session ends and retried until confirmed). Phase 95: uncertain create without id fences the provider until owner console attestation, with an estimate reserved (not a provider-confirmed destroy). Phase 166-R gate repair serializes approval/driver registration and rechecks current creation state before recovery (`src/compute_rental_api.rs`). Tested against a stand-in provider only: no real provider and no real GPU were used. No provider catalogue; billing in credits is not planned |
| internet-watch, keep-awake, skill-cleanup | Missing | — | |
| organization and shared-projects | Partial | `src/access_roles.rs`, `src/studio_workspaces.rs` | Shared instance with three roles; no per-project sharing or take-over |
| provider-retry | Partial | `src/workflow_resilience.rs`, `src/workflow_model.rs`, `integrations/openai_chat.py`, `tests/studio_phase172_provider_wait_smoke.py` | Up to 3 retries per node, short backoff; Phase 172: a retry waits what the provider asked for with `Retry-After` or `retry-after-ms` on a 429 or 503, shown as **Next try** in the run's events; a wait of more than five minutes, or than the run's time leaves, is not cut short: the step fails at once and is not started again by itself; only for the step that made the call (`llm`, first call of `agent`): no wait inside a harness or chat turn, none shared by the other calls to that provider, no reading of `x-ratelimit-reset-*`, no wait until a subscription's limit resets |
| provider-usage | Partial | `src/studio_analytics.rs` | Token and cost analytics; no subscription plan usage |
| provider-cloudroom-agent and provider-uncensored (paid with Cloud Credits) | Not planned | — | Reddington registers local or own-key models, including abliterated ones |
| push-notifications | Partial | `src/workflow_notify.rs`, `web/notifications-feed.js` | In-app feed and Slack/Discord/Telegram/webhook alerts; no browser or OS notifications |
| secrets (masked form, values written to a dotenv file) | Missing | — | By design no secret value is entered in the Studio |
| sites and the hosting skill (published static sites) | Missing | — | |
| storage skill (private files to 5 GB) | Partial | `src/workspace_files.rs` | Local File Vault, 10 MB per file |
| snippets | Partial | `src/prompt_library.rs` | Prompt templates with variables; no inline expansion |
| swarm | Partial | `src/workflow_crew.rs`, `src/harness_api.rs`, `web/cloudroom-chat.js` | Fixed crew members; explicit operator dispatch to existing independent ACP children (Phase 137); no automatic task split or coordination |
| tasks | Partial | `src/profile_kanban.rs`, `web/profile-kanban.js`, `web/editor.js` | Per-profile board with cards and dependencies, moved by hand; Phase 186-R restores access in the private profile view; no delegation |
| workflows (durable multi-agent workflows) | Has | `src/workflow_nodes.rs`, `src/sqlite.rs` | As a visual graph, not JavaScript |
| streamer-mode, time-in-cloudroom, wallpaper | Not planned | — | Cosmetic |

### 4. Bundled skills

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| browser-harness (drive a real browser) | Missing | — | Searched `browser`, `screenshot` |
| deepapi (web search, research, scraping) | Partial | `src/workflow_web_extract.rs` | Page reader only; no search |
| Prompt skills: adr-verbatim, decisions, file-tree, malware-scan, risky-changes, self-archive, setup-help | Missing | — | No bundled skill content |

## Hermes Agent

### 1. What it is and how it runs

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Interactive CLI and TUI | Missing | — | `reddington run` executes one workflow; there is no chat CLI |
| Desktop app and mobile apps | Missing | — | |
| Webapp with a sign-in gate | Has | `web/index.html`, `src/identity.rs` | |
| Gateway: one process for channels, schedules and API | Has | `src/main.rs`, `src/channel_gateways.rs` | No service installer |
| Install methods and platforms | Partial | `Dockerfile` | cargo and Docker; no install script, Nix, Windows or Termux packages |
| Hermes Cloud | Not planned | — | |
| Import from other agents; 17 UI languages | Missing | — | The n8n converter is the only importer (Phase 61: triggers, conditions, expressions that read one field, list, date, hash, stop and respond nodes; Phase 80: If nodes with several tests; Phase 81: Merge as a join; Phase 84: AI Agent, Basic LLM Chain and OpenAI message nodes become `llm` nodes; Phase 97: AI Agent with enabled Calculator becomes `agent` with the native calculator only, `src/n8n_convert_ai.rs`; other integrations remain partial); Phase 211-R preserves the converter input JSON from the Studio and refuses duplicate object keys before preview/save (`src/integrations_hub_api.rs`, `web/integrations-hub.js`); UI is English |

### 2. Agent loop

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Tool-calling loop | Has | `src/agent_runtime.rs`, `src/main.rs` | Plain-JSON tool protocol; Phase 111 records incomplete loops as failures, with bounded follow-up calls and no automatic repeat of side effects |
| API modes (chat completions, Responses, Anthropic, Bedrock, Codex app server) | Partial | `src/model_providers.rs` | OpenAI-compatible chat completions only |
| Iteration limit and wall-clock budget | Has | `src/agent_tools.rs`, `src/agent_runtime.rs` | 1–16 tool calls, step time budget, run ceilings |
| Parallel tool calls, `execute_code`, subagent options and receipts | Missing | — | One tool call per model reply |
| Planning (`todo_list`, `/plan`) | Partial | `src/permission.rs`, `src/agent_todo.rs`, `src/agent_runtime.rs` | `plan` mode is a dry run; Phase 112 adds native attempt-local todo list/write, not cross-session persistence or slash commands |
| Subagents (`delegate_task`) | Partial | `src/workflow_crew.rs`, `src/delegation.rs` | Crew and sub-workflow on the canvas; agent delegation covers two pure tools only |
| Standing goals and `/loop` | Partial | `src/profile_goals.rs`, `src/workspace_routines.rs` | Goal records moved by hand, scheduled routines; no judge loop |
| Kanban with a dispatcher that starts agents | Partial | `src/profile_kanban.rs` | Manual board; no dispatcher |
| Mixture of Agents | Partial | `src/workflow_crew.rs` | `parallel_merge` and `debate` crews; Phase 149 scopes the crew task prompt to its executing run and records the actual task; not a provider |
| Context compression, context engines, prompt caching | Partial | `src/harness_compaction.rs`, `tests/studio_phase122_harness_compaction_smoke.py` | Phase 122 supports explicitly reviewed ACP thread summaries, optional draft by a selected local model and a fresh native session with summarized earlier context; not native Hermes context compression, automatic compaction, a general context engine or prompt caching |
| Interruption and turn controls (steer, queue, `/stop`, `/btw`, `/retry`, `/undo`) | Partial | `src/token_streams.rs`, `src/side_chat.rs` | Stop, Side Chat, fork; no steer, queue or retry |
| Retries, fallback chain, outage recovery | Partial | `src/workflow_resilience.rs`, `src/workflow_router.rs` | Node retry up to 3 (up to 5 attempts with `retry`); Phase 172: a retry waits what a provider asked for on a 429 or 503 (`Retry-After`, `retry-after-ms`), and a step asked to wait more than five minutes fails at once instead of calling early; fallback only inside a `router` node and an agent's fallback provider; no retry inside an agent's tool loop, no jittered backoff, no credential rotation, no recovery of a chat turn after an outage |
| Tool-loop guardrails and verify-on-stop | Partial | `src/agent_runtime.rs`, `tests/studio_phase111_agent_loop_failure_smoke.py` | Phase 111 bounds iteration/time and reports incomplete model/tool loops as failure without ordinary retry after a tool may have had side effects; no independent verification of the final answer or Hermes verify-on-stop equivalent |
| Checkpoints and rollback of files | Partial | `src/session_checkpoints.rs`, `src/workflow_checkpoint_resume.rs` | Session snapshots; Phase 86 local, revision-pinned continuation after an engine-created checkpoint in a stopped linear workflow; skill and workflow versions; no file snapshots |

### 3. Tools and toolsets

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Toolsets and presets | Partial | `src/agent_tools.rs` | `allowed_tools` per node or profile; no named sets |
| Terminal, background processes, remote backends | Partial | `src/agent_tools.rs` | `shell_run`: foreground, local, 1–60 s, off by default; Phase 207-R (`src/agent_tools.rs`) aborts and joins abandoned stdout/stderr reader tasks after a bounded grace, aborts them on cancellation; Phase 208-R (`src/sandbox.rs`, `src/agent_runtime.rs`) refuses successful sandbox shell cleanup when the dedicated UID is still occupied or a visible process scan is uncertain; Phase 209-R (`src/harness_api.rs`) also fails the ACP chat turn and clears its resumable native session when cleanup is unconfirmed; shared mode remains non-isolated |
| File tools and LSP diagnostics | Partial | `src/agent_tools.rs` | list, read, write; Phase 131 rejects resolved symbolic aliases into the private session directory; Phase 132 checks ownership and multiply linked files along lexical and resolved sandbox paths (`src/sandbox.rs`); Phase 133 adds `fs_search` for one bounded text file (line numbers only); Phase 134 adds `fs_patch` for one exact literal replacement with a unique occurrence; Phase 138 bounds and scopes listing and reading; Phase 139 bounds final append size, checks credential-shaped append boundaries and refuses hard-linked/special-mode writes; Phase 175-R adds `fs_find`, bounded name-only recursive search of authorized regular files/directories; Phase 176-R adds bounded recursive literal UTF-8 content search with only paths and line numbers; no unified diff or diagnostics |
| Web extract | Has | `src/workflow_web_extract.rs` | Also the agent tool `web_fetch`; Phase 90 removes hidden inline HTML and pinned model replies from both research templates; Phase 148 uses run-local templates and retains the exact prepared request for extraction settlement |
| Web search and its backends, `x_search`, browser tools, credential vault, computer use | Missing | — | Searched `web_search`, `browser`, `computer_use` |
| Vision and video analysis | Partial | `src/workflow_media.rs` | Images with recognized MIME-matching raster headers reach multimodal model paths; no full decoder, no real provider capability check, no agent tool, no video |
| Image and video generation, TTS, speech-to-text, voice mode | Missing | — | Searched `tts`, `image_gen`, `whisper` |
| `clarify` | Partial | `src/workflow_human_input.rs` | Form node; not callable by an agent |
| Memory and skills tools | Has | `src/agent_tools.rs`, `src/agent_memory.rs` | |
| Other tools: cron, kanban, connections, catalog, desktop, phone, Discord admin, Home Assistant, A2A, tool search | Partial | `src/agent_schedule.rs` | Phase 179-R offers read-only current-workflow Studio schedule discovery; no agent-managed cron or other tools in this group |
| MCP client | Partial | `src/mcp_connectors.rs`, `src/workflow_mcp_tool.rs` | stdio and HTTP, bounded same-group cleanup on normal helper close (Phase 203-R), write deadline (Phase 204-R), and helper SIGKILL with intact guardian (Phase 205-R); no sampling, elicitation, resources, mTLS or spend limits |
| MCP server | Partial | `src/mcp_server.rs` | Phase 150: published workflows as tools; the agent itself, its sessions and its skills are not exposed |
| Nous Tool Gateway | Not planned | — | Paid subscription service |
| Outbound messaging | Has | `src/workflow_notify.rs`, `src/channel_gateways.rs` | |

### 4. Memory

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Built-in memory with tool and prompt injection | Has | `src/agent_memory.rs` | 256 entries per agent; no separate user profile file |
| Write approval and scanning of entries | Partial | `src/agent_tools.rs`, `src/agent_memory.rs` | Tools follow the node's permission mode, no staged review; secret material is refused, no injection or Unicode scan |
| Background review; user modelling; external providers | Missing | — | |
| Session search | Partial | `src/studio_chat.rs`, `src/agent_runtime.rs` | Thread search in Studio; Phase 143 adds explicit native `session_search` for literal title matches in up to 500 recent workflow-linked threads of the current run and workspace; Phase 177-R records trusted workflow-chat run provenance; Phase 178-R uses `src/chat_run_origin.rs` for explicitly enabled, bounded search of earlier messages in that one origin thread; no arbitrary thread or cross-workflow search |
| Learning journey | Partial | `src/agent_memory.rs` | List and delete memories, skill version list including explicit activation changes (Phase 106); no broader timeline |
| Isolation per agent | Has | `src/profile_scope.rs`, `src/agent_memory.rs` | |

### 5. Skills

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| SKILL.md format | Partial | `src/skill_markdown.rs`, `src/skill_registry_api.rs`, `web/visual-explorer.js` | Phase 110: name/description scalar front matter and Markdown instructions, imported disabled; Phase 146 accepts single quotes and restricted two-space-indented folded/literal description blocks; no other metadata, general YAML, resources or tool grants |
| Progressive disclosure and self-authoring | Has | `src/agent_tools.rs`, `src/agent_memory.rs` | `skill_list`, `skill_read`, create, update, rollback |
| `/learn`, curator, project-local and per-channel skills | Missing | — | |
| Bundled (43) and optional (142) skills | Missing | — | |
| Skills Hub and trust levels | Partial | `src/studio_packages.rs` | Skills travel in hash-checked packages; no hub, no trust tiers |

### 6. Messaging gateways

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Platforms (21 bundled, 8 catalog) | Partial | `src/channel_gateways.rs` | Telegram, Slack, WhatsApp (Evolution), Discord via relay; none run against the real service |
| Media, voice, files, reactions, typing, streaming | Missing | — | Text only |
| Allow-lists, DM pairing, admin tiers, group rules | Missing | — | Searched `pairing`, `allowed_users`; requests are verified per channel secret only |
| Reliability (ledger, resume, circuit breaker) | Partial | `src/channel_gateways.rs` | Message log, duplicate-webhook guard, retried routine delivery |
| In-chat commands and cross-surface handoff | Missing | — | |
| Inbound webhooks (HMAC, templates, recipes) | Partial | `src/studio_triggers_api.rs` | Shared secret or bearer, Basic or JWT (HS256) since Phase 76; HMAC only for Slack |
| Several agents with separate bots | Has | `src/channel_gateways.rs` | One gateway per workflow or agent profile |

### 7. Scheduling and automation

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Cron scheduler | Has | `src/workflow_schedule.rs`, `src/workflow_schedule_supervisor.rs` | |
| Schedule formats and job features | Partial | `src/studio_triggers.rs`, `src/schedule_zone.rs` | `@every`, `interval:N`, 5-field cron with lists, ranges and names, `@daily`-style shortcuts, time zone (Phase 78), one time and no other with `at:` (Phase 157) or a length of time after the line is set with `in:30m` (Phase 177, `one_shot_due` in `src/workflow_nodes.rs`), a schedule that repeats spread with `jitter:5m` at its end (Phase 179, `next_due_ms` in `src/workflow_nodes.rs`: up to 1 hour later, worked out from the trigger's place and the time and so not unpredictable); no natural language, and a length of time is one unit (`in:90m`, not `in:1h30m`) |
| Scheduling by the agent in natural language | Partial | `src/workflow_generate.rs` | Generator sets a schedule trigger from a prompt; no agent tool |
| Script-only jobs and event-triggered jobs | Has | `src/studio_triggers.rs` | A workflow without model nodes; webhook triggers |
| Delivery targets | Partial | `src/profile_routine_delivery.rs`, `src/channel_gateways.rs` | Local inbox and one chat per rule |
| Failure handling | Partial | `src/studio_dlq.rs`, `src/studio_doctor.rs` | Dead-letter queue with manual replay, paused triggers; Phase 178: `reddington doctor` and the Studio's self-check say how many failed runs wait in the queue, among the checks of the installation; no automatic re-run and no reminders |

### 8. Models and providers

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| OAuth and subscription providers; subscription proxy | Missing | — | |
| API-key providers and cloud platforms | Partial | `src/model_providers.rs` | Any OpenAI-compatible base URL; no native Anthropic, Gemini, Bedrock, Vertex, Azure |
| Local models, custom endpoints, model switching | Has | `src/model_discovery.rs`, `src/studio_chat.rs` | Ollama, llama.cpp, LM Studio, vLLM discovery |
| Fallbacks | Partial | `src/workflow_router.rs` | Only inside a `router` node |
| Credential pools, provider routing, auxiliary models | Missing | — | |
| Credential storage | Has | `src/model_providers.rs` | `api_key_env` names |
| External secret sources | Missing | — | |

### 9. Safety and isolation

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Isolation postures | Partial | `Dockerfile` | Whole process in Docker; no per-tool sandbox backend |
| Command approval and per-tool rules | Partial | `src/permission.rs`, `src/approvals_inbox.rs` | Approval per node; tools inside an agent loop are not approved one by one |
| Approval scope and hardline blocklist | Missing | — | Searched `rm -rf`, `allowlist` |
| YOLO mode | Has | `src/permission.rs` | `full_access` |
| File-write safety, secrets kept from child processes, redaction, SSRF guard | Has | `src/agent_tools.rs`, `src/workflow_mcp_tool.rs`, `src/workflow_http.rs`, `integrations/net_guard.py` | The SSRF guard covers the `http` and `web_extract` tools. An MCP server over HTTP is reached at the address its owner configured, private or not. Phase 138 bounds directory inspection and hides inaccessible entries; file reads enforce their actual byte bound. Phase 139 checks final append size and credential shape, and rejects hard-linked/special-mode writes. Phase 141 removes credential-shaped object keys from shared redaction paths and redacts agent tool results before clipping (`src/workflow_nodes.rs`, `src/workflow_resilience.rs`). No website blocklist |
| Docker hardening and egress proxy | Missing | — | `Dockerfile` sets no user, capability or resource limits |
| Content and supply-chain scanning | Missing | — | |
| Managed scope | Partial | `src/ops_guard.rs` | Instance ceilings a workflow cannot raise; nothing else is pinned |

### 10. Configuration, profiles, sessions, research

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Configuration, setup wizard, doctor | Partial | `src/studio_system.rs`, `src/studio_doctor.rs`, `src/doctor_cli.rs` | Env vars and a self-check; Phase 178: `reddington doctor [--json]` checks, without a server, the settings a start refuses, the database file and its layout, and the self-check on it, each with a level and a fix (the self-check in System Health shows the same levels and fixes); it mends nothing itself, covers six of the start-up settings, and makes no call to a provider; no setup wizard |
| Profiles | Has | `src/agent_profiles.rs` | |
| Agent distributions and backup | Partial | `src/workspace_bundle.rs` | Bundles carry workflows, prompts, skills; not agent profiles |
| Personality | Partial | `src/studio_chat.rs` | Persona per thread; no presets |
| Context files and `@` references; skins, themes, pets | Missing | — | Appearance items are cosmetic: the owner may reclassify |
| Session storage, resume, pinning; usage analytics | Has | `src/studio_chat.rs`, `src/studio_analytics.rs` | |
| Session export | Partial | `src/studio_chat_api.rs` | Markdown and JSON |
| Trajectory export and compression | Missing | — | |
| Batch runs over a dataset | Partial | `src/eval_suites.rs` | Eval suites across providers; no resumable batch runner |

### 11. Extensibility

| Capability | Status | Evidence in Reddington | Gap or note |
| --- | --- | --- | --- |
| Plugin system | Partial | `src/integrations_hub.rs` | Declarative HTTP, MCP and script operations; no code plugins |
| Plugin SDK, catalog, desktop plugin SDK | Missing | — | |
| Hooks (lifecycle, shell, signed webhooks) | Missing | — | Searched `hook`: only webhooks |
| API server | Partial | `src/published_apps_api.rs` | `/v1/chat/completions` and `/v1/models` for published workflows; Phase 102: `stream: true` sends the answer as the model writes it when the workflow ends in one model node; Phase 151: `/v1/responses` for text in and one text message out, plain or as typed events (`src/openai_responses.rs`); responses are not stored, no tools of the caller's own |
| ACP server, TUI protocol, Python library, A2A | Missing | — | Searched `a2a` |
| Observability (OpenTelemetry, Langfuse) | Missing | — | |
| Open WebUI as a front end; Buzz; Teams pipeline | Unverified | `src/published_apps_api.rs` | An OpenAI-compatible endpoint exists; not tried with Open WebUI; no Buzz or Teams code |

## Largest gaps, in suggested order

Licences come first. n8n's source and assets must not be copied: its licence does not allow it and `AGENTS.md` forbids it, so every n8n item below is an independent implementation from behaviour. Cloudroom is Apache-2.0 and Hermes Agent is MIT; reusing code from either needs attribution and a per-file licence and dependency review first.

Sizes: S = days, M = one phase, L = several phases.

**Asked for by the owner on 2026-12-26, ahead of this order:** an isolated sandbox per agent session on the owner's own server (started in Phase 53 for workflow runs: `src/sandbox.rs`; the Hermes isolation gate stays pending), GPU work on a machine the owner already has, over SSH (done in Phase 54: `src/compute.rs`; not checked against a real GPU) and GPU sessions on the owner's own provider account (done in Phase 55: `src/compute_rental.rs`; tested against a stand-in provider only, so the first use with a real account needs the owner watching the provider's console). A hosted service for other people stays out, by the owner's decision, until the service is sold.

1. Data and flow nodes (n8n) — done as `transform` operations: sort, limit, dedupe, summarize/aggregate, split out (Phase 57); date and time, hash/HMAC, encodings, merge and compare of two lists (Phase 59); stop-and-error and respond-to-webhook with webhook answer modes (Phase 60). Named time zones in date operations since Phase 79, including calendar month/year differences since Phase 108 (the system's zone database, no dependency). Left: MD5/SHA-1 and JWT (each needs a dependency), binary responses, SQL-style merge.
2. Expression functions and drag-to-map (n8n) — M. Done: 33 functions on template tokens, list positions and `$now` (Phase 62). Phase 105: binary arithmetic between numeric input fields. Phase 109: drag tokens from the Map Data picker onto supported fields. Phase 128: literal conditional `if_equal`; Phase 163-R: scalar field operands for equality and its two results. Phase 183-R: exact-string field operands for replace, split and join. Phase 185-R: scalar fallback and exact integer sizing field operands. Phase 188-R: exact date format, amount, unit and zone field operands. Phase 189-R: bounded exact dynamic pluck field. Phase 191-R: bounded linear boolean composition. Phase 193-R: native drag from the separate input pane. Phase 196-R: click/drag from field-preview table; JSON catalog read-only. Phase 220-R: explicit bounded, redacted JSON sample of one recorded source. Phase 221-R: bounded read-only table for sampled object arrays. Left: nested arbitrary compound comparisons and full item-stream table/unfiltered raw JSON data views
3. Webhook and schedule options (n8n, Hermes) — done. One-shot times `at:` on triggers and routines (Phase 157), files on a webhook, as a form or as the body, into the File Vault (Phase 156), a test URL that listens for one call (Phase 153), response modes (Phase 60), cron lists and ranges (Phase 61), Basic/JWT, CORS preflight, IP list and raw body (Phase 76), schedule time zone, names and shortcuts (Phase 78)
4. Editor ergonomics: selection of several nodes, run up to a node, tags and folders, convert to sub-workflow (n8n) — M. Done: deactivate, duplicate, copy/paste of one node (Phase 77), run up to node (Phase 82), multi-select and group movement (Phase 94), confirmed and undoable deletion of selected ordinary linear chains (Phase 142), bounded static chain copy/paste (Phase 164-R) direct duplication (Phase 165-R), and mouse rectangle selection (Phase 166-R)
5. Agent loop depth: context compression, loop guardrails, queued and steered messages, todo tool (Hermes, Cloudroom) — M. Phase 111: incomplete tool loops fail honestly, bounded follow-up and no automatic re-execution after a loop stop. Phase 112: bounded attempt-local todo list/write. ACP threads: reviewed context compaction (Phase 122), queued prompt configuration fencing (Phase 123), inert crash recovery drafts (Phase 124), cumulative protocol time reservations (Phase 125). Remaining: native context steering, token/cost limits, real harness qualification.
6. Delegation an agent can call: child agents with their own context, swarm, dispatcher for the kanban (Hermes, Cloudroom) — M. Phases 127 and 137: people can create independent ACP children, read status and explicitly dispatch one prompt to selected children; agent-driven creation, automatic parent notification and dynamic task decomposition are not implemented.
7. Agent tools: file search and exact literal patch (Phases 133–134), bounded and scoped listing/read (Phase 138); Phase 143 adds bounded linked session title search; Phases 175-R and 176-R add bounded recursive name and literal content search; Phase 178-R adds bounded message search in the admitted workflow chat only; Phase 179-R adds read-only current-workflow schedule discovery; remaining background processes, clarify, agent-managed cron, general message-content search, command blocklist (Hermes, Cloudroom) — M
8. SKILL.md import/export, a bundled skill set, skill curator (Hermes, Cloudroom, n8n) — M. Phases 110 and 146: portable two-field SKILL.md import/export and restricted description scalars; left: richer metadata, resource files, bundled skills and curator
9. MCP server: expose workflows and agents as MCP tools (n8n, Hermes) — M. Done: published workflows as tools at `/mcp` and `/mcp/{slug}` (Phase 150). Left: agents as tools, a stream with progress, OAuth for clients
10. Gateway controls: allow-lists, pairing, mention rules, in-chat commands (Hermes) — M
11. API surface: scoped keys with expiry, OpenAPI file, `/v1/responses` (n8n, Hermes) — M. Done: streaming on `/v1/chat/completions` while the model writes (Phase 102), API keys with a role and an end (Phase 107), `/v1/responses` for published workflows (Phase 151), an OpenAPI document of the routes a program uses (Phase 152). Left: stored responses
12. Housekeeping: save options, custom execution data, log levels (n8n) — M. Done: run keep time (Phase 100), workflow timeout (Phase 103), run keep count (Phase 105), Prometheus metrics at `/api/system/metrics` (Phase 106; a read-only API key for a scraper since Phase 107), a keep time for run data per workflow, apart for success and failure (Phase 108; the run stays listed, unlike n8n's "do not save")
13. Git work: branch or worktree per agent session, repo sync (Cloudroom) — L. Phase 113: independent local seeded repositories in isolated ACP threads; repository sync and setup/teardown scripts remain missing
14. Session teleport and enrolment of other machines (Cloudroom) — L
15. Localhost previews and published static sites (Cloudroom) — L

Items 16–25 each need a new dependency, a paid service, real third-party accounts or an owner decision; the flag says which.

16. External coding harnesses as CLIs with recorded sessions, queue, sleep and wake (Cloudroom) — L — needs real Claude Code, Codex and Pi accounts to verify
17. Native app nodes and triggers, GitHub issues and pull requests, and the four existing channel gateways checked against real services (n8n, Hermes, Cloudroom) — L — needs real third-party accounts
18. Native provider APIs (Anthropic, Gemini, Bedrock, Vertex), subscription logins, credential pools (n8n, Hermes) — M — needs accounts; subscription logins need an owner decision
19. Desktop app, phone access, browser notifications (Cloudroom, Hermes) — L — new dependency (app shell); phone access needs a relay service or the owner's own tunnel
20. Web search, browser automation, computer use, image/video/voice (Hermes, Cloudroom) — L — new dependencies and paid APIs
21. JavaScript code node and expressions; OS-level sandbox for code and shell (n8n, Hermes, Cloudroom) — L — new dependency
22. Vector store and embeddings for the knowledge base, reranking (n8n) — M — new dependency or model
23. Encrypted credential store, secret vaults, encryption at rest, 2FA, SSO, SCIM (n8n) — L — owner decision on keys; new dependencies
24. PostgreSQL, multi-host queue, high availability (n8n) — L — separate line of pull requests; new dependency
25. Any reuse of Hermes or Cloudroom code; a first tagged release (all) — owner decision: per-file licence review, release approval

## Where Reddington already goes further

Only items shown in Reddington's code and not shown in the three inventories.

| Item | Evidence | What the inventories show instead |
| --- | --- | --- |
| Configured credentials store environment-variable names, not their resolved values | `src/credential_profiles.rs`, `src/model_providers.rs`, `src/workspace_vars.rs` | n8n keeps encrypted values; Hermes keeps keys in `.env` and `auth.json`. No in-product credential entry. Phase 167-R adds a narrow new-revision provider-key fence; Phase 181-R applies that detector to new run admission and raw run idempotency keys; Phase 223-R masks recognized legacy sensitive variable values in the variable HTTP response and rejects known sensitive values on new writes (src/workspace_vars.rs, src/workspace_vars_api.rs); Phase 224-R refuses bundle/package exports with selected legacy sensitive variable rows or known literal copies (src/workspace_bundle.rs, src/studio_packages.rs); Phase 225-R applies the known-value fence to individual workflow API and CLI exports, including historical revisions (src/workflow_resilience.rs); Phase 226-R applies that fence to JSON and Markdown transcript exports (src/studio_chat.rs); arbitrary user-supplied data and historical documents may still contain secret material, so this is not a global no-secret-storage claim |
| Ceilings per run on model tokens, estimated cost and steps, for any workflow and its sub-workflows, checked before a call is sent | `src/run_limits.rs` | Nearest: n8n agent cost caps (Preview) and periodic execution caps `[paid]`; Hermes turn and time budgets; Cloudroom per-workflow call caps |
| Published endpoints serve only a revision whose whole test suite passed | `src/release_gate.rs` | n8n has human reviews `[paid]` and evaluations, not a test-gated endpoint |
| Streamed text from worker processes is fenced by attempt, so a worker that lost its lease cannot write into the retry | `src/run_token_relay.rs` | Not described in any inventory |
| Worker pool and separate worker processes on SQLite alone | `src/queue_workers.rs`, `Cargo.toml` | n8n's queue mode needs Redis and PostgreSQL. Not claimed against Cloudroom, whose core is also one Rust service. Reddington still needs `python3` for its helper scripts |
| Providers classed `standard`/`abliterated` and `local`/`cloud`, with a router that falls back on refusal | `src/model_providers.rs`, `src/workflow_router.rs` | No refusal-based fallback in the inventories |
| Model arena with pick-a-winner, run-to-run diff, execution profiler, preflight checker | `src/studio_arena.rs`, `src/run_compare.rs`, `src/run_profile.rs`, `src/workflow_preflight.rs` | Not listed for the other products |
