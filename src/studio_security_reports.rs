//! Passive workspace risk reports kept in the Studio audit log.
use crate::model::{Error, MAX_NODES, Result, valid_id};
use crate::model_providers::contains_secret_material;
use crate::permission::{ActionClass, PermissionMode, is_plan, requires_approval};
use crate::sqlite::SqliteStore;
use crate::studio_audit::AuditDraft;
use crate::studio_workspaces::resolve_workspace_id;
use crate::workflow_data_table::TableOperation;
use crate::workflow_http::HttpMethod;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const REPORT_KIND: &str = "security_risk";
const REPORT_VERSION: u8 = 1;
const MAX_RESOURCES: usize = 128;
const MAX_FINDINGS: usize = 100;
const MAX_REPORTS: usize = 10;
const NOT_EVALUATED: &[&str] = &[
    "External reachability and live authentication",
    "Credential values, validity and unused credentials",
    "Live host, filesystem contents and installed extension checks",
    "Version freshness and dependency vulnerabilities",
    "General SQL, runtime effects and controls outside the stated metadata rules",
];

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Rule {
    AppWithoutAuth,
    WebhookWithoutAuth,
    HttpMutationWithoutApproval,
    PrivateHttpAllowed,
    CredentialReferenceUnavailable,
    TableMutationWithoutApproval,
    VaultIngestWithoutApproval,
}

impl Rule {
    fn description(self) -> (&'static str, &'static str, &'static str, &'static str) {
        match self {
            Self::AppWithoutAuth => (
                "ingress",
                "review",
                "An enabled published app has no authentication reference.",
                "Confirm that public access is intended or configure authentication on the app.",
            ),
            Self::WebhookWithoutAuth => (
                "ingress",
                "review",
                "An enabled webhook has neither a credential reference nor a configured IP restriction.",
                "Confirm that this ingress is intended or add authentication to the published webhook.",
            ),
            Self::HttpMutationWithoutApproval => (
                "nodes",
                "warning",
                "An enabled HTTP mutation can run without approval under the saved permission mode.",
                "Use a permission mode that requires approval for mutations, or disable the node.",
            ),
            Self::PrivateHttpAllowed => (
                "nodes",
                "review",
                "An enabled HTTP node allows connections to private hosts.",
                "Confirm the private network access is needed and remove the exception when possible.",
            ),
            Self::CredentialReferenceUnavailable => (
                "credentials",
                "warning",
                "An enabled node refers to a credential profile unavailable in this workspace.",
                "Choose a credential profile from this workspace or remove the reference.",
            ),
            Self::TableMutationWithoutApproval => (
                "database",
                "warning",
                "An enabled data-table node can modify workspace records without approval.",
                "Require approval for mutations or use a read-only table operation.",
            ),
            Self::VaultIngestWithoutApproval => (
                "files",
                "warning",
                "An enabled media node can ingest a registered workspace file into Knowledge without approval.",
                "Require approval for ingestion or use a read-only media operation.",
            ),
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
struct Finding {
    rule_id: Rule,
    workflow_id: Option<String>,
    revision: Option<i64>,
    node_id: Option<String>,
    resource_id: Option<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
struct Coverage {
    workflows_examined: usize,
    webhooks_examined: usize,
    apps_examined: usize,
    unreadable_revisions: usize,
    truncated: bool,
    findings_omitted: usize,
}

#[derive(Debug, Deserialize, Serialize)]
struct ReportBody {
    report_kind: String,
    report_version: u8,
    findings: Vec<Finding>,
    coverage: Coverage,
}

fn safe_id(id: Option<&str>) -> Option<String> {
    id.filter(|id| valid_id(id) && !contains_secret_material(id))
        .map(str::to_owned)
}

fn report_workspace(workspace: &str) -> Result<String> {
    let workspace = resolve_workspace_id(Some(workspace))?;
    if contains_secret_material(&workspace) {
        return Err(Error::Invalid("invalid report workspace".into()));
    }
    Ok(workspace)
}

impl ReportBody {
    fn add(
        &mut self,
        rule: Rule,
        workflow: &str,
        revision: Option<i64>,
        node: Option<&str>,
        resource: Option<&str>,
    ) {
        if self.findings.len() >= MAX_FINDINGS {
            self.coverage.findings_omitted += 1;
            self.coverage.truncated = true;
            return;
        }
        self.findings.push(Finding {
            rule_id: rule,
            workflow_id: safe_id(Some(workflow)),
            revision,
            node_id: safe_id(node),
            resource_id: safe_id(resource),
        });
    }

    fn into_view(self, id: String, workspace: &str, created_at: i64) -> Value {
        let findings: Vec<_> = self
            .findings
            .into_iter()
            .map(|finding| {
                let (category, severity, message, remediation) = finding.rule_id.description();
                serde_json::json!({
                    "rule_id": finding.rule_id, "category": category, "severity": severity,
                    "message": message, "remediation": remediation,
                    "workflow_id": safe_id(finding.workflow_id.as_deref()),
                    "revision": finding.revision.filter(|rev| *rev > 0),
                    "node_id": safe_id(finding.node_id.as_deref()),
                    "resource_id": safe_id(finding.resource_id.as_deref()),
                })
            })
            .collect();
        serde_json::json!({
            "id": id, "workspace_id": workspace, "created_at": created_at,
            "report_version": REPORT_VERSION, "findings": findings, "coverage": self.coverage,
            "not_evaluated": NOT_EVALUATED,
        })
    }
}

fn scan_workflows(tx: &Connection, workspace: &str, report: &mut ReportBody) -> Result<()> {
    let mut workflows = tx.prepare(
        "SELECT w.id,w.revision,
             CASE WHEN json_valid(r.document) THEN COALESCE(
                json_type(r.document,'$.nodes')='array'
                AND json_array_length(r.document,'$.nodes') BETWEEN 1 AND ?3
                AND NOT EXISTS (
                    SELECT 1 FROM json_each(r.document,'$.nodes') item WHERE item.type<>'object'
                ), 0)
             ELSE 0 END
         FROM workflows w LEFT JOIN revisions r ON r.workflow_id=w.id AND r.revision=w.revision
         WHERE COALESCE(w.workspace_id,'default')=?1
         ORDER BY w.id LIMIT ?2",
    )?;
    let mut workflows = workflows.query(params![workspace, MAX_RESOURCES + 1, MAX_NODES])?;
    // SQL projects only identifiers, permission, method and flags. It never
    // hands the saved graph, targets, prompts or credential bindings to the report.
    let mut nodes = tx.prepare(
        "WITH picked AS (
           SELECT
               json_extract(n.value,'$.id') AS node_id,
               json_extract(n.value,'$.kind') AS kind,
               COALESCE(json_extract(n.value,'$.permission_mode'),
                        json_extract(r.document,'$.permission_mode')) AS mode,
               json_extract(n.value,'$.http.method') AS method,
               COALESCE(json_extract(n.value,'$.http.allow_private_hosts'),0)=1 AS private_http,
               CASE WHEN json_type(n.value,'$.data_table')='object'
                    THEN COALESCE(json_extract(n.value,'$.data_table.operation'),'insert')
               END AS table_operation,
               CASE WHEN json_extract(n.value,'$.kind')='media'
                       AND (json_extract(n.value,'$.media.mode')='ingest_knowledge'
                            OR (json_extract(n.value,'$.media.auto_ingest')=1
                                AND COALESCE(json_extract(n.value,'$.media.mode'),'extract_text')
                                    IN ('extract_text','parse_table')))
                    THEN trim(json_extract(n.value,'$.media.file_id'))
               END AS vault_file,
               CASE json_extract(n.value,'$.kind')
                WHEN 'http' THEN json_extract(n.value,'$.http.credential_profile_id')
                WHEN 'web_extract' THEN json_extract(n.value,'$.web_extract.credential_profile_id')
                WHEN 'notify' THEN json_extract(n.value,'$.notify.credential_profile_id')
               END AS credential
           FROM revisions r JOIN json_each(r.document, '$.nodes') n
           WHERE r.workflow_id=?1 AND r.revision=?2
             AND n.type='object' AND COALESCE(json_extract(n.value,'$.disabled'),0)=0
             AND COALESCE(json_extract(r.document,'$.permission_mode'),'auto')<>'plan'
             AND NOT (COALESCE(json_extract(n.value,'$.pin_enabled'),0)=1
                      AND COALESCE(json_type(n.value,'$.pinned_output'),'null')<>'null')
         )
         SELECT node_id,kind,mode,method,private_http,
                credential IS NOT NULL AND NOT EXISTS (
                    SELECT 1 FROM credential_profiles c WHERE c.id=picked.credential AND c.workspace_id=?3
                ),
                table_operation,
                EXISTS (SELECT 1 FROM workspace_files f WHERE f.id=picked.vault_file AND f.workspace_id=?3)
         FROM picked ORDER BY node_id",
    )?;
    for index in 0..=MAX_RESOURCES {
        let Some(row) = workflows.next()? else { break };
        if index == MAX_RESOURCES {
            report.coverage.truncated = true;
            break;
        }
        report.coverage.workflows_examined += 1;
        if !row.get::<_, bool>(2)? {
            report.coverage.unreadable_revisions += 1;
            continue;
        }
        let id: String = row.get(0)?;
        let revision: i64 = row.get(1)?;
        let mut result = nodes.query(params![id, revision, workspace])?;
        while let Some(node) = result.next()? {
            let node_id: Option<String> = node.get(0)?;
            let kind: Option<String> = node.get(1)?;
            let mode = node.get::<_, Option<String>>(2)?;
            let mode = mode.as_deref().map(PermissionMode::parse).transpose();
            let Ok(mode) = mode else { continue };
            let mode = mode.unwrap_or(crate::permission::DEFAULT_MODE);
            if is_plan(mode) {
                continue;
            }
            if node.get::<_, bool>(5)? {
                report.add(
                    Rule::CredentialReferenceUnavailable,
                    &id,
                    Some(revision),
                    node_id.as_deref(),
                    None,
                );
            }
            if !requires_approval(mode, ActionClass::Mutating) {
                let rule = match kind.as_deref() {
                    Some("http") => node
                        .get::<_, Option<String>>(3)?
                        .map_or(Some(HttpMethod::default()), |method| {
                            serde_json::from_value::<HttpMethod>(Value::String(method)).ok()
                        })
                        .is_some_and(HttpMethod::mutating)
                        .then_some(Rule::HttpMutationWithoutApproval),
                    Some("data_table") => node
                        .get::<_, Option<String>>(6)?
                        .and_then(|operation| {
                            serde_json::from_value::<TableOperation>(Value::String(operation)).ok()
                        })
                        .is_some_and(TableOperation::mutating)
                        .then_some(Rule::TableMutationWithoutApproval),
                    Some("media") if node.get::<_, bool>(7)? => {
                        Some(Rule::VaultIngestWithoutApproval)
                    }
                    _ => None,
                };
                if let Some(rule) = rule {
                    report.add(rule, &id, Some(revision), node_id.as_deref(), None);
                }
            }
            if kind.as_deref() == Some("http") && node.get::<_, bool>(4)? {
                report.add(
                    Rule::PrivateHttpAllowed,
                    &id,
                    Some(revision),
                    node_id.as_deref(),
                    None,
                );
            }
        }
    }
    Ok(())
}

fn scan_ingress(tx: &Connection, workspace: &str, report: &mut ReportBody) -> Result<()> {
    let mut webhooks = tx.prepare(
        "SELECT t.id,t.workflow_id,t.node_id,COALESCE(t.publication_revision,w.revision),
             t.auth_env_var IS NULL,
             COALESCE(json_extract(n.value,'$.trigger.options.auth'),'secret'),
             COALESCE(json_array_length(n.value,'$.trigger.options.allowed_ips'),0),
             n.value IS NOT NULL
               AND COALESCE(json_type(n.value,'$.trigger.options'),'null') IN ('object','null')
               AND COALESCE(json_type(n.value,'$.trigger.options.auth'),'null') IN ('text','null')
               AND COALESCE(json_type(n.value,'$.trigger.options.allowed_ips'),'null') IN ('array','null')
         FROM trigger_registrations t JOIN workflows w ON w.id=t.workflow_id
         LEFT JOIN revisions r ON r.workflow_id=w.id AND r.revision=COALESCE(t.publication_revision,w.revision)
         LEFT JOIN json_each(CASE WHEN json_valid(r.document) THEN r.document ELSE '{}' END,'$.nodes') n
            ON json_extract(CASE WHEN n.type='object' THEN n.value ELSE '{}' END,'$.id')=t.node_id
               AND COALESCE(json_extract(CASE WHEN json_valid(r.document) THEN r.document ELSE '{}' END,'$.permission_mode'),'auto')<>'plan'
               AND json_extract(CASE WHEN n.type='object' THEN n.value ELSE '{}' END,'$.kind')='trigger'
               AND COALESCE(json_extract(CASE WHEN n.type='object' THEN n.value ELSE '{}' END,'$.disabled'),0)=0
         WHERE t.workspace_id=?1 AND COALESCE(w.workspace_id,'default')=?1
           AND t.enabled=1 AND t.trigger_type='webhook'
         ORDER BY t.id LIMIT ?2",
    )?;
    let mut webhooks = webhooks.query(params![workspace, MAX_RESOURCES + 1])?;
    for index in 0..=MAX_RESOURCES {
        let Some(row) = webhooks.next()? else { break };
        if index == MAX_RESOURCES {
            report.coverage.truncated = true;
            break;
        }
        report.coverage.webhooks_examined += 1;
        if row.get::<_, bool>(7)?
            && row.get::<_, bool>(4)?
            && row.get::<_, String>(5)? == "secret"
            && row.get::<_, i64>(6)? == 0
        {
            // Only the default mode opens without an auth reference.
            // Basic, JWT and signature modes fail closed in authorize_webhook.
            report.add(
                Rule::WebhookWithoutAuth,
                &row.get::<_, String>(1)?,
                row.get(3)?,
                Some(&row.get::<_, String>(2)?),
                Some(&row.get::<_, String>(0)?),
            );
        }
    }
    let mut apps = tx.prepare(
        "SELECT p.id,p.workflow_id,w.revision,COALESCE(p.auth_env_var,'')=''
         FROM published_apps p JOIN workflows w ON w.id=p.workflow_id
         WHERE p.workspace_id=?1 AND COALESCE(w.workspace_id,'default')=?1 AND p.enabled=1
         ORDER BY p.id LIMIT ?2",
    )?;
    let mut apps = apps.query(params![workspace, MAX_RESOURCES + 1])?;
    for index in 0..=MAX_RESOURCES {
        let Some(row) = apps.next()? else { break };
        if index == MAX_RESOURCES {
            report.coverage.truncated = true;
            break;
        }
        report.coverage.apps_examined += 1;
        if row.get::<_, bool>(3)? {
            report.add(
                Rule::AppWithoutAuth,
                &row.get::<_, String>(1)?,
                row.get(2)?,
                None,
                Some(&row.get::<_, String>(0)?),
            );
        }
    }
    Ok(())
}

impl SqliteStore {
    pub fn create_security_report(&mut self, workspace: &str, now: i64) -> Result<Value> {
        let workspace = report_workspace(workspace)?;
        let mut report = ReportBody {
            report_kind: REPORT_KIND.into(),
            report_version: REPORT_VERSION,
            findings: Vec::new(),
            coverage: Coverage::default(),
        };
        let snapshot = self.connection.unchecked_transaction()?;
        self.require_workspace(&workspace)?;
        scan_workflows(&snapshot, &workspace, &mut report)?;
        scan_ingress(&snapshot, &workspace, &mut report)?;
        snapshot.commit()?;
        let event = self.record_audit(
            AuditDraft {
                workspace_id: &workspace,
                entity_type: "workspace",
                entity_id: &workspace,
                entity_name: "Workspace security report",
                action: "create",
                summary: "Recorded a passive workspace security report.",
                metadata: serde_json::to_value(&report).map_err(|_| {
                    Error::Storage("could not encode workspace security report".into())
                })?,
            },
            now,
        )?;
        Ok(report.into_view(event.id, &workspace, event.created_at))
    }

    pub fn security_reports(&self, workspace: &str) -> Result<Vec<Value>> {
        let workspace = report_workspace(workspace)?;
        let snapshot = self.connection.unchecked_transaction()?;
        self.require_workspace(&workspace)?;
        let reports = {
            let mut statement = snapshot.prepare(
                "SELECT id,created_at,metadata_json FROM audit_events
                 WHERE workspace_id=?1 AND entity_type='workspace' AND entity_id=?1 AND action='create'
                   AND CASE WHEN length(CAST(metadata_json AS BLOB))<=262144 AND json_valid(metadata_json)
                            THEN json_extract(metadata_json,'$.report_kind')=?2
                             AND json_extract(metadata_json,'$.report_version')=?3
                            ELSE 0 END
                 ORDER BY created_at DESC,rowid DESC LIMIT ?4",
            )?;
            let mut rows =
                statement.query(params![workspace, REPORT_KIND, REPORT_VERSION, MAX_REPORTS])?;
            let mut reports = Vec::new();
            while let Some(row) = rows.next()? {
                let stored: String = row.get(2)?;
                let report: ReportBody = serde_json::from_str(&stored).map_err(|_| {
                    Error::Storage("saved workspace security report is invalid".into())
                })?;
                if report.findings.len() > MAX_FINDINGS {
                    return Err(Error::Storage(
                        "saved workspace security report exceeds its limit".into(),
                    ));
                }
                let id: String = row.get(0)?;
                let Some(id) = safe_id(Some(&id)) else {
                    continue;
                };
                reports.push(report.into_view(id, &workspace, row.get(1)?));
            }
            reports
        };
        snapshot.commit()?;
        Ok(reports)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn findings_are_capped_and_references_are_safe() {
        let mut report = ReportBody {
            report_kind: REPORT_KIND.into(),
            report_version: REPORT_VERSION,
            findings: Vec::new(),
            coverage: Coverage::default(),
        };
        for _ in 0..=MAX_FINDINGS {
            report.add(
                Rule::AppWithoutAuth,
                "flow",
                Some(1),
                Some("contains whitespace"),
                None,
            );
        }
        assert_eq!(report.findings.len(), MAX_FINDINGS);
        assert_eq!(report.coverage.findings_omitted, 1);
        assert!(report.coverage.truncated);
        assert!(
            report
                .findings
                .iter()
                .all(|finding| finding.node_id.is_none())
        );
    }
}
