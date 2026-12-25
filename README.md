<p align="center">
  <img src="branding/logo/reddington.png" alt="Reddington" width="240">
</p>

# Reddington

**High-performance visual orchestration platform** for autonomous AI agents, intelligent workflows, persistent memory, continuous learning and multi-agent collaboration.

Reddington combines the visual workflow model of **n8n** with the agent capabilities of **Hermes** (Nous Research):

- Visual workflow editor (canvas, nodes, edges, revisions)
- Durable execution engine (Rust + SQLite)
- Local operator identity & profiles
- Persistent memory, skills, goals, Kanban and routines
- MCP tool approval and workflow steps
- Hermes ACP integration (local models, broker, supervision)
- Schedules and webhooks

---

## Consolidated Visual Studio (N8N Graph + Cloudroom Chat)

The Studio on `consolidate/v0.1-editor` is one workspace with two equally complete surfaces:

- **N8N-style canvas** — every capability is a visual node you can add, wire, inspect, auto-layout, and run
- **Cloudroom-style Chat / Split** — the same workflows, plans, comparisons, Side Chat, and approvals from a prompt panel

`Cmd/Ctrl+K` opens the unified command palette for actions, node insert, model discovery, analytics, prompt libraries, eval suites, live triggers, run history, and jumping to providers, agents, skills, MCP connectors, routines, checkpoints, templates, and workspaces.

### Quickstart

```sh
cargo run --locked
```

Open **http://127.0.0.1:3217**. Full Studio usage, schema 1–15 nodes, permission modes, teleport, the compare arena, and the workspace knowledge base are in [`docs/CONSOLIDATION_STUDIO_GUIDE.md`](docs/CONSOLIDATION_STUDIO_GUIDE.md).

---

## Current consolidation status

This branch (`consolidate/v0.1-editor`) is the **recommended entry point** as of December 2026.

It brings together the most advanced workflow + Studio work from the feature branches:

- Workflow IR with conditions, timed waits, joins and durable batches
- Browser Studio with visual editor
- Schedules and webhooks
- Identity, memory, skills, profile inference, MCP and agent features

The original `main` branch only contains the initial README commit. All real progress lives in the feature branches and is now consolidated here.

### Run locally

```sh
# Requires Rust (rustup)
cargo run --locked
```

Then open **http://127.0.0.1:3217**

- Edit the sample workflow
- Save a revision
- Run it with a JSON object
- The editor shows node outputs, execution events and saved runs

SQLite persists revisions and checkpoints in `.reddington/workflows.sqlite` by default.

Environment variables:
- `REDDINGTON_ADDR` — change address/port
- `REDDINGTON_DB` — change database file

The local development server assumes a **single trusted local operator**.

---

## Architecture (high level)

```
Editor (web)  →  API + Authorization  →  SQLite (definitions, runs, outbox)
                                          ↓
                                    Runtime + Workers
                                          ↓
                              Policy / Approvals / Executors
                                          ↓
                         Models · MCP · Hermes ACP · Connectors
```

See `docs/architecture/README.md` and the many ADRs under `docs/decisions/`.

---

## Editor & Workflows — improvement roadmap (this branch)

### Already working
- Canvas with draggable nodes
- Node types: Manual trigger, Set fields, Condition, Timed wait, Join, Batch, MCP pure
- Wire drawing with branch ports (true/false)
- Inspector for node configuration
- Run history + live events
- Schedules and Webhooks panels

### Planned / in progress improvements on this consolidate branch
1. **Visual polish** — clearer node colors by kind, better selection feedback, improved grid
2. **Node palette** — more discoverable and consistent
3. **Connection UX** — easier wiring (click-to-connect improvements)
4. **Zoom / pan** on the canvas
5. **Better mobile / keyboard support**
6. **More node kinds** exposed in the Studio as they become stable in the engine

---

## Development process

The project uses a strict **RADES** claim-based workflow with many small, focused feature branches (`feat/f1-*` and `rades/claims/*`). Each feature has contracts, acceptance tests and evidence.

See `ROADMAP.md` for the full phase plan.

---

## License

Apache-2.0 — see [LICENSE](LICENSE) and [NOTICE](NOTICE).

---

**Next steps for contributors / agents**

1. Prefer working on top of `consolidate/v0.1-editor`
2. Keep changes focused (one concern per PR when possible)
3. Respect the existing contracts in `docs/phase-1/` and the ADRs
4. When improving the editor, prioritize UX parity with n8n while keeping the Rust runtime contracts intact
