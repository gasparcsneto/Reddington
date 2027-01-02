//! Studio access roles. Sign-in is optional: without `REDDINGTON_AUTH_FILE`
//! the local user is the owner. With it, every signed-in principal has one
//! role and each API route requires a minimum role to read and to write.
use crate::model::Result;
use rusqlite::Transaction;
use serde::Serialize;

pub(crate) const SCHEMA_VERSION: i64 = 57;
const _: () = assert!(SCHEMA_VERSION > crate::channel_gateways::SCHEMA_VERSION);
/// Actor recorded for changes made outside a signed-in request.
pub const SYSTEM_ACTOR: &str = "system";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StudioRole {
    /// Reads workflows, runs, chats and dashboards. Changes nothing.
    Viewer,
    /// Builds, runs and tests workflows, chats and workspace data.
    Editor,
    /// Everything, including providers, credentials, integrations, channels,
    /// workspaces, budgets, publishing, approvals of effects and the audit log.
    Owner,
}

impl StudioRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Viewer => "viewer",
            Self::Editor => "editor",
            Self::Owner => "owner",
        }
    }
}

use StudioRole::{Editor, Owner, Viewer};

/// `(route prefix, role needed to read, role needed to write)`. A prefix
/// matches whole path segments; the longest match wins. Routes that match
/// nothing need the owner, so a new route is closed until it is listed here.
const POLICY: &[(&str, StudioRole, StudioRole)] = &[
    ("/api/access", Viewer, Owner),
    ("/api/access/members", Owner, Owner),
    // Building and running.
    ("/api/workflows", Viewer, Editor),
    ("/api/workflow-drafts", Editor, Editor),
    ("/api/workflows/{id}/publish", Viewer, Owner),
    (
        "/api/workflows/{id}/revisions/{revision}/schedule-revocation",
        Owner,
        Owner,
    ),
    ("/api/workflow-templates", Viewer, Editor),
    ("/api/runs", Viewer, Editor),
    ("/api/run-history/presets", Editor, Editor),
    ("/api/run-history/actions", Owner, Owner),
    ("/api/runs/{id}/dispatch-receipts", Owner, Owner),
    ("/api/runs/{id}/diagnostics/replay", Viewer, Owner),
    ("/api/nodes", Viewer, Editor),
    ("/api/navigator", Viewer, Editor),
    ("/api/expressions", Viewer, Editor),
    ("/api/streams", Viewer, Editor),
    ("/api/events", Viewer, Editor),
    ("/api/status", Viewer, Editor),
    ("/api/triggers", Viewer, Editor),
    ("/api/routines", Viewer, Editor),
    ("/api/dlq", Viewer, Editor),
    ("/api/cache", Viewer, Editor),
    ("/api/checkpoints", Viewer, Editor),
    ("/api/human-tasks", Viewer, Editor),
    ("/api/approvals", Viewer, Editor),
    ("/api/notifications", Viewer, Editor),
    ("/api/analytics", Viewer, Editor),
    // Chat, agents and their libraries.
    ("/api/chat", Viewer, Editor),
    ("/api/chat/sessions/{id}/search-grants", Owner, Owner),
    ("/api/side-chat", Viewer, Editor),
    ("/api/arena", Viewer, Editor),
    ("/api/inference", Editor, Editor),
    ("/api/prompts", Viewer, Editor),
    ("/api/evals", Viewer, Editor),
    ("/api/agent-profiles", Viewer, Editor),
    ("/api/agent-toolsets", Viewer, Editor),
    ("/api/agent-tools", Viewer, Editor),
    ("/api/agent-memory", Viewer, Editor),
    ("/api/sandboxes", Viewer, Editor),
    ("/api/harnesses", Viewer, Owner),
    // Registering a machine is the owner's; opening a session on one is an editor's.
    ("/api/compute", Viewer, Owner),
    ("/api/compute/sessions", Viewer, Editor),
    ("/api/compute/rentals", Viewer, Editor),
    ("/api/compute/rentals/{id}/reconcile", Owner, Owner),
    ("/api/studio-skills", Viewer, Editor),
    ("/api/workspace-memory", Viewer, Editor),
    // Workspace data.
    ("/api/tables", Viewer, Editor),
    ("/api/files", Viewer, Editor),
    ("/api/knowledge", Viewer, Editor),
    ("/api/variables", Viewer, Editor),
    // Packages bring workflows and data; they map onto existing configuration only.
    ("/api/packages", Viewer, Editor),
    // Instance configuration: readable (it holds names of environment variables,
    // never their values) so nodes can be configured; only the owner changes it.
    ("/api/models", Viewer, Owner),
    ("/api/tools", Viewer, Owner),
    ("/api/providers", Viewer, Owner),
    ("/api/model-providers", Viewer, Owner),
    ("/api/mcp-connectors", Viewer, Owner),
    ("/api/integrations", Viewer, Owner),
    // Reading a curl command into the fields of a node stores nothing and
    // changes no configuration: it is part of building a workflow.
    ("/api/integrations/curl", Viewer, Editor),
    ("/api/credentials", Viewer, Owner),
    ("/api/channels", Viewer, Owner),
    ("/api/workspaces", Viewer, Owner),
    ("/api/published", Viewer, Owner),
    // Published workflows as MCP tools: every message is a POST, and a
    // call runs a workflow.
    ("/mcp", Editor, Editor),
    ("/api/effects", Viewer, Owner),
    ("/api/system", Viewer, Owner),
    ("/api/system/security-reports", Owner, Owner),
    ("/api/system/diagnostics", Owner, Owner),
    // The description of the API: anyone who may read may read it.
    ("/api/openapi.json", Viewer, Owner),
];

/// The least role that may call `method` on the matched route pattern.
pub fn required_role(method: &str, route: &str) -> StudioRole {
    let read = matches!(method, "GET" | "HEAD");
    POLICY
        .iter()
        .filter(|(prefix, _, _)| {
            route == *prefix
                || route
                    .strip_prefix(prefix)
                    .is_some_and(|rest| rest.starts_with('/'))
        })
        .max_by_key(|(prefix, _, _)| prefix.len())
        .map_or(
            Owner,
            |(_, reader, writer)| if read { *reader } else { *writer },
        )
}

/// What each role may do, for the Studio and for `GET /api/access`.
pub fn describe() -> serde_json::Value {
    serde_json::json!([
        {"role": "owner", "summary": "Full access, including providers, credentials, integrations, channels, workspaces, budgets, publishing and the audit log."},
        {"role": "editor", "summary": "Builds, runs and tests workflows, chats, agents and workspace data. Cannot change instance configuration."},
        {"role": "viewer", "summary": "Read-only: sees workflows, runs, chats and dashboards."},
    ])
}

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    let has_actor = tx
        .prepare("SELECT 1 FROM pragma_table_info('audit_events') WHERE name='actor'")?
        .exists([])?;
    if !has_actor {
        // Events written before sign-in roles existed were made by the local operator.
        tx.execute_batch(
            "ALTER TABLE audit_events ADD COLUMN actor TEXT NOT NULL DEFAULT 'local-operator';
             ALTER TABLE audit_events ADD COLUMN actor_role TEXT NOT NULL DEFAULT 'owner';
             CREATE INDEX IF NOT EXISTS audit_events_actor ON audit_events(actor, created_at DESC);",
        )?;
    }
    tx.execute_batch("PRAGMA user_version=57;")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_are_ordered_and_unknown_routes_need_the_owner() {
        assert!(Viewer < Editor && Editor < Owner);
        assert_eq!(required_role("GET", "/api/some-new-admin-route"), Owner);
        assert_eq!(required_role("POST", "/api/some-new-admin-route"), Owner);
        assert_eq!(required_role("GET", "/api/audit"), Owner);
        assert_eq!(required_role("GET", "/api/mcp/pure/approvals"), Owner);
        assert_eq!(
            required_role("GET", "/api/chat/sessions/{id}/search-grants"),
            Owner
        );
        assert_eq!(
            required_role("POST", "/api/chat/sessions/{id}/search-grants"),
            Owner
        );
        assert_eq!(
            required_role("DELETE", "/api/chat/sessions/{id}/search-grants/{grant_id}"),
            Owner,
        );
        assert_eq!(required_role("GET", "/api/agents/{profile}/goals"), Owner);
    }

    #[test]
    fn viewers_read_editors_build_owners_configure() {
        for route in [
            "/api/workflows",
            "/api/workflows/{id}",
            "/api/runs/{id}",
            "/api/chat/sessions",
        ] {
            assert_eq!(required_role("GET", route), Viewer, "{route}");
            assert_eq!(required_role("HEAD", route), Viewer, "{route}");
            for method in ["POST", "PUT", "PATCH", "DELETE"] {
                assert_eq!(required_role(method, route), Editor, "{method} {route}");
            }
        }
        for route in [
            "/api/model-providers",
            "/api/mcp-connectors/{id}",
            "/api/integrations/plugins",
            "/api/workspaces/{id}/budget",
        ] {
            assert_eq!(required_role("GET", route), Viewer, "{route}");
            assert_eq!(required_role("POST", route), Owner, "{route}");
            assert_eq!(required_role("DELETE", route), Owner, "{route}");
        }
        assert_eq!(required_role("GET", "/api/credentials"), Viewer);
        assert_eq!(required_role("POST", "/api/credentials"), Owner);
        assert_eq!(required_role("GET", "/api/channels/{id}/messages"), Viewer);
        assert_eq!(required_role("POST", "/api/channels/{id}/send"), Owner);
        assert_eq!(required_role("GET", "/api/integrations/oauth"), Viewer);
        assert_eq!(
            required_role("POST", "/api/integrations/curl/import"),
            Editor
        );
        assert_eq!(
            required_role("POST", "/api/integrations/n8n/convert"),
            Owner
        );
        assert_eq!(
            required_role("POST", "/api/integrations/oauth/{id}/authorize"),
            Owner
        );
        // A model call costs money even though it changes nothing.
        assert_eq!(required_role("GET", "/api/inference"), Editor);
    }

    #[test]
    fn the_owner_describes_rental_providers_and_editors_approve() {
        for path in [
            "/api/compute/providers",
            "/api/compute/providers/{id}/quote",
        ] {
            assert_eq!(required_role("GET", path), Viewer, "{path}");
        }
        assert_eq!(required_role("POST", "/api/compute/providers"), Owner);
        assert_eq!(
            required_role("DELETE", "/api/compute/providers/{id}"),
            Owner
        );
        for path in ["/api/compute/rentals", "/api/compute/rentals/{id}/stop"] {
            assert_eq!(required_role("POST", path), Editor, "{path}");
        }
    }

    #[test]
    fn the_owner_registers_compute_hosts_and_editors_open_sessions() {
        assert_eq!(required_role("GET", "/api/compute"), Viewer);
        for route in [
            "/api/compute/hosts",
            "/api/compute/hosts/{id}/scan",
            "/api/compute/hosts/{id}/test",
        ] {
            assert_eq!(required_role("POST", route), Owner, "{route}");
        }
        assert_eq!(required_role("DELETE", "/api/compute/hosts/{id}"), Owner);
        for route in [
            "/api/compute/sessions",
            "/api/compute/sessions/{id}/stop",
            "/api/compute/sessions/{id}/run",
        ] {
            assert_eq!(required_role("POST", route), Editor, "{route}");
        }
    }

    #[test]
    fn longer_prefixes_override_and_only_whole_segments_match() {
        assert_eq!(
            required_role("POST", "/api/workflows/{id}/versions"),
            Editor
        );
        assert_eq!(required_role("POST", "/api/workflows/{id}/publish"), Owner);
        assert_eq!(required_role("GET", "/api/access"), Viewer);
        assert_eq!(required_role("GET", "/api/access/members"), Owner);
        assert_eq!(required_role("POST", "/api/system/self-check"), Owner);
        assert_eq!(required_role("GET", "/api/system/security-reports"), Owner);
        assert_eq!(required_role("GET", "/api/system/diagnostics"), Owner);
        assert_eq!(required_role("POST", "/api/system/security-reports"), Owner);
        assert_eq!(required_role("GET", "/api/system/health"), Viewer);
        assert_eq!(required_role("GET", "/api/system/metrics"), Viewer);
        // "/api/workflows" must not open "/api/workflow-webhooks" or "/api/workflows-admin".
        assert_eq!(required_role("GET", "/api/workflow-webhooks"), Owner);
        assert_eq!(required_role("GET", "/api/workflows-admin"), Owner);
        assert_eq!(required_role("GET", "/api/run/{slug}"), Owner);
        // Tools over MCP run workflows: an editor, whatever the method.
        assert_eq!(required_role("POST", "/mcp"), Editor);
        assert_eq!(required_role("GET", "/mcp"), Editor);
        assert_eq!(required_role("GET", "/api/openapi.json"), Viewer);
        assert_eq!(required_role("POST", "/mcpx"), Owner);
    }
}
