//! Shareable packages. A `.reddington.json` package carries chosen workflows
//! with the prompts, skills, data-table schemas and variables they use, and
//! declares what it needs from the instance it is imported into: model
//! providers, credential profiles, MCP connectors and environment variables.
//! It never carries secret values. On import the needs are mapped to what the
//! local instance has, and the workflows are rewritten to match.
use crate::model::{Error, Result, valid_id, valid_text};
use crate::ports::WorkflowStore;
use crate::sqlite::SqliteStore;
use crate::workspace_bundle::{ImportMode, ImportRequest, assert_secret_hygiene};
use crate::workspace_tables::{CreateTableRequest, MAX_TABLES, TableColumn};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const SCHEMA_VERSION: i64 = 58;
const _: () = assert!(SCHEMA_VERSION > crate::access_roles::SCHEMA_VERSION);
pub const FORMAT: &str = "reddington.package";
pub const PACKAGE_VERSION: u64 = 1;
pub const MAX_PACKAGE_BYTES: usize = 4 * 1024 * 1024;
const MAX_WORKFLOWS: usize = 50;

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS studio_packages (
            id TEXT NOT NULL,
            workspace_id TEXT NOT NULL,
            name TEXT NOT NULL,
            version TEXT NOT NULL,
            description TEXT NOT NULL,
            author TEXT NOT NULL,
            digest TEXT NOT NULL,
            summary_json TEXT NOT NULL,
            installed_ms INTEGER NOT NULL,
            installed_by TEXT NOT NULL,
            PRIMARY KEY(workspace_id, id)
        );
        PRAGMA user_version=58;",
    )?;
    Ok(())
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportRequest {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub workflow_ids: Vec<String>,
    #[serde(default)]
    pub prompt_ids: Vec<String>,
    #[serde(default)]
    pub skill_ids: Vec<String>,
    #[serde(default)]
    pub table_names: Vec<String>,
    /// Also pack the sub-workflows, skills, tables and variables the chosen workflows use.
    #[serde(default = "yes")]
    pub include_dependencies: bool,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportPackage {
    pub package: Value,
    #[serde(default)]
    pub workspace_id: Option<String>,
    /// Package provider id -> local provider id.
    #[serde(default)]
    pub provider_map: BTreeMap<String, String>,
    #[serde(default)]
    pub credential_map: BTreeMap<String, String>,
    #[serde(default)]
    pub connector_map: BTreeMap<String, String>,
    #[serde(default)]
    pub mode: ImportMode,
    #[serde(default)]
    pub dry_run: bool,
}

/// What a workflow refers to outside itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct References {
    pub providers: BTreeSet<String>,
    pub credentials: BTreeSet<String>,
    pub connectors: BTreeSet<String>,
    pub tables: BTreeSet<String>,
    pub workflows: BTreeSet<String>,
    pub skills: BTreeSet<String>,
    pub variables: BTreeSet<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    Provider,
    Credential,
    Connector,
    Table,
    Workflow,
    Skill,
}

fn slot(key: &str) -> Option<Slot> {
    Some(match key {
        "provider_id" | "fallback_provider_id" | "default_provider_id" | "provider_chain" => {
            Slot::Provider
        }
        "credential_profile_id" => Slot::Credential,
        "connector_id" => Slot::Connector,
        "table_name" => Slot::Table,
        "workflow_id" | "error_workflow_id" => Slot::Workflow,
        "skill_id" | "skill_ids" | "allowed_skills" => Slot::Skill,
        _ => return None,
    })
}

/// Visits every reference in a workflow document; `visit` may replace the id.
fn walk(value: &mut Value, visit: &mut dyn FnMut(Slot, &mut String), text: &mut dyn FnMut(&str)) {
    match value {
        Value::String(found) => text(found),
        Value::Array(items) => items.iter_mut().for_each(|item| walk(item, visit, text)),
        Value::Object(map) => {
            for (key, item) in map.iter_mut() {
                match (slot(key), item) {
                    (Some(kind), Value::String(id)) if !id.is_empty() && !id.contains("{{") => {
                        visit(kind, id)
                    }
                    (Some(kind), Value::Array(ids)) => {
                        for id in ids.iter_mut() {
                            if let Value::String(id) = id {
                                visit(kind, id);
                            }
                        }
                    }
                    (_, item) => walk(item, visit, text),
                }
            }
        }
        _ => {}
    }
}

/// Collects the references of one workflow document.
pub fn references(workflow: &Value) -> References {
    let mut found = References::default();
    let mut variables = BTreeSet::new();
    let mut copy = workflow.clone();
    walk(
        &mut copy,
        &mut |kind, id| {
            let set = match kind {
                Slot::Provider => &mut found.providers,
                Slot::Credential => &mut found.credentials,
                Slot::Connector => &mut found.connectors,
                Slot::Table => &mut found.tables,
                Slot::Workflow => &mut found.workflows,
                Slot::Skill => &mut found.skills,
            };
            set.insert(id.clone());
        },
        &mut |text| {
            let mut rest = text;
            while let Some(start) = rest.find("{{vars.") {
                let tail = &rest[start + 7..];
                let name: String = tail
                    .chars()
                    .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
                    .collect();
                if !name.is_empty() {
                    variables.insert(name);
                }
                rest = tail;
            }
        },
    );
    found.variables = variables;
    found
}

/// Rewrites provider, credential and connector ids according to the maps.
pub fn remap(
    workflow: &mut Value,
    providers: &BTreeMap<String, String>,
    credentials: &BTreeMap<String, String>,
    connectors: &BTreeMap<String, String>,
) {
    walk(
        workflow,
        &mut |kind, id| {
            let map = match kind {
                Slot::Provider => providers,
                Slot::Credential => credentials,
                Slot::Connector => connectors,
                _ => return,
            };
            if let Some(local) = map.get(id.as_str()) {
                id.clone_from(local);
            }
        },
        &mut |_| {},
    );
}

/// SHA-256 of the package without its `integrity` member. Object keys are
/// serialised in sorted order, so the digest does not depend on formatting.
pub fn digest(package: &Value) -> String {
    let mut body = package.clone();
    if let Some(map) = body.as_object_mut() {
        map.remove("integrity");
    }
    Sha256::digest(body.to_string().as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn list<'a>(package: &'a Value, pointer: &str) -> &'a [Value] {
    package
        .pointer(pointer)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

/// Validate all table definitions to be created before any package writes.
/// Existing tables retain their schema and rows. Duplicate package names
/// are ambiguous even when they refer to an existing local table.
fn plan_package_tables(
    package: &Value,
    workspace_id: &str,
    existing: &BTreeSet<&str>,
) -> Result<(Vec<CreateTableRequest>, usize)> {
    if package
        .pointer("/contents/data_tables")
        .is_some_and(|tables| !tables.is_array())
    {
        return Err(Error::Invalid(
            "package data_tables must be an array".into(),
        ));
    }
    let mut seen = BTreeSet::new();
    let mut create = Vec::new();
    let mut kept = 0;
    for table in list(package, "/contents/data_tables") {
        let name = text(table, "name");
        if !seen.insert(name) {
            return Err(Error::Invalid(format!(
                "duplicate package table name {name}"
            )));
        }
        if existing.contains(name) {
            kept += 1;
            continue;
        }
        let columns: Vec<TableColumn> = serde_json::from_value(table["columns"].clone())
            .map_err(|_| Error::Invalid(format!("invalid columns for table {name}")))?;
        let request = CreateTableRequest {
            workspace_id: Some(workspace_id.to_owned()),
            name: name.to_owned(),
            description: text(table, "description").to_owned(),
            columns,
        };
        request.validate_definition()?;
        create.push(request);
    }
    if !create.is_empty() && existing.len() + create.len() > MAX_TABLES as usize {
        return Err(Error::Invalid(
            "workspaces support at most 64 data tables".into(),
        ));
    }
    Ok((create, kept))
}

// Use the same reference walker as export and remap. An incomplete manifest
// must not bypass the existing compatibility and explicit mapping checks.
fn mapped_requirement_ids<'a>(
    package: &'a Value,
    pointer: &str,
    label: &str,
) -> Result<BTreeSet<&'a str>> {
    let invalid = |message: &str| Error::Invalid(format!("invalid package: {message}"));
    let mut declared = BTreeSet::new();
    if let Some(requirements) = package.pointer(pointer) {
        let entries = requirements
            .as_array()
            .ok_or_else(|| invalid(&format!("{label} requirements must be an array")))?;
        for entry in entries {
            let id = text(entry, "id");
            if id.is_empty() {
                return Err(invalid(&format!("{label} requirement must have an id")));
            }
            if !declared.insert(id) {
                return Err(invalid(&format!("duplicate {label} requirement id")));
            }
        }
    }
    Ok(declared)
}

fn validate_mapped_requirements(package: &Value) -> Result<()> {
    let providers = mapped_requirement_ids(package, "/requirements/providers", "provider")?;
    let credentials = mapped_requirement_ids(package, "/requirements/credentials", "credential")?;
    let connectors =
        mapped_requirement_ids(package, "/requirements/mcp_connectors", "MCP connector")?;
    let groups = [
        ("provider", providers),
        ("credential", credentials),
        ("MCP connector", connectors),
    ];
    for workflow in list(package, "/contents/workflows") {
        let found = references(workflow);
        let actual = [found.providers, found.credentials, found.connectors];
        for ((label, declared), actual) in groups.iter().zip(actual) {
            if actual.iter().any(|id| !declared.contains(id.as_str())) {
                return Err(Error::Invalid(format!(
                    "invalid package: workflow {label} reference missing from requirements"
                )));
            }
        }
    }
    Ok(())
}

/// Checks a package's shape, integrity and secret hygiene.
pub fn validate(package: &Value) -> Result<()> {
    let invalid = |message: &str| Error::Invalid(format!("invalid package: {message}"));
    if text(package, "format") != FORMAT {
        return Err(invalid("`format` must be reddington.package"));
    }
    if package.get("package_version").and_then(Value::as_u64) != Some(PACKAGE_VERSION) {
        return Err(invalid("`package_version` must be 1"));
    }
    if !valid_id(text(package, "id")) || !valid_text(text(package, "name"), 120, false) {
        return Err(invalid("missing or invalid `id` or `name`"));
    }
    let version = text(package, "version");
    if version.is_empty()
        || version.len() > 32
        || !version
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ".-+".contains(ch))
    {
        return Err(invalid("`version` must look like 1.0.0"));
    }
    if package.to_string().len() > MAX_PACKAGE_BYTES {
        return Err(invalid("larger than 4 MiB"));
    }
    if list(package, "/contents/workflows").len() > MAX_WORKFLOWS {
        return Err(invalid("more than 50 workflows"));
    }
    match package.pointer("/integrity/sha256").and_then(Value::as_str) {
        Some(stated) if stated == digest(package) => {}
        Some(_) => {
            return Err(invalid(
                "the contents do not match the integrity hash (the file was changed after export)",
            ));
        }
        None => return Err(invalid("missing `integrity.sha256`")),
    }
    assert_secret_hygiene(package).map_err(|error| match error {
        Error::Invalid(message) => Error::Invalid(message.replace("bundle", "package")),
        other => other,
    })?;
    validate_mapped_requirements(package)
}

fn env_template(package_name: &str, requirements: &Value) -> String {
    let mut lines = vec![format!(
        "# Environment for the package \"{package_name}\". Fill in the values; never commit this file."
    )];
    let mut seen = BTreeSet::new();
    for (group, label) in [
        ("providers", "model provider"),
        ("credentials", "credential"),
        ("mcp_connectors", "MCP connector"),
    ] {
        for item in list(requirements, &format!("/{group}")) {
            for key in ["api_key_env", "env_var_name", "secondary_env_var_name"] {
                let name = text(item, key);
                if !name.is_empty() && seen.insert(name.to_owned()) {
                    lines.push(format!("# {label}: {}", text(item, "name")));
                    lines.push(format!("{name}="));
                }
            }
        }
    }
    lines.join("\n") + "\n"
}

// A coincident identifier is not proof of resource compatibility. Unknown
// requirements may be mapped explicitly, but never selected implicitly.
fn resource_choices<'a>(
    id: &str,
    typed: bool,
    resources: impl IntoIterator<Item = (&'a str, bool)>,
) -> (&'static str, Option<&'a str>, Vec<&'a str>) {
    let mut collision = false;
    let mut available = None;
    let mut candidates = Vec::new();
    for (local_id, compatible) in resources {
        if local_id == id {
            collision = true;
            if typed && compatible {
                available = Some(local_id);
                continue;
            }
        }
        if compatible {
            candidates.push(local_id);
        }
    }
    let status = if available.is_some() {
        "available"
    } else if collision {
        "incompatible"
    } else if candidates.is_empty() {
        "missing"
    } else {
        "needs_mapping"
    };
    let suggested = if available.is_some() {
        available
    } else if typed {
        candidates.first().copied()
    } else {
        None
    };
    (status, suggested, candidates)
}

impl SqliteStore {
    /// Builds a package from the chosen workflows, prompts, skills and tables.
    pub fn export_package(&mut self, request: &ExportRequest, now: i64) -> Result<Value> {
        let workspace_id =
            crate::studio_workspaces::resolve_workspace_id(request.workspace_id.as_deref())?;
        self.require_workspace(&workspace_id)?;
        if request.workflow_ids.is_empty()
            && request.prompt_ids.is_empty()
            && request.skill_ids.is_empty()
            && request.table_names.is_empty()
        {
            return Err(Error::Invalid(
                "choose at least one workflow, prompt, skill or table to pack".into(),
            ));
        }
        // Workflows, following sub-workflow and error-workflow references.
        let mut workflows: BTreeMap<String, Value> = BTreeMap::new();
        let mut queue: Vec<String> = request.workflow_ids.clone();
        let mut refs = References::default();
        let mut missing_workflows = BTreeSet::new();
        while let Some(id) = queue.pop() {
            if workflows.contains_key(&id) {
                continue;
            }
            let chosen = request.workflow_ids.contains(&id);
            let revision = match self.revision(&id, None) {
                Ok(revision)
                    if self
                        .workflow_workspace_id(&id)
                        .is_ok_and(|owner| owner == workspace_id) =>
                {
                    revision
                }
                _ if chosen => {
                    return Err(Error::Invalid(format!(
                        "workflow {id} is not in this workspace"
                    )));
                }
                _ => {
                    missing_workflows.insert(id);
                    continue;
                }
            };
            let document = serde_json::to_value(&revision.workflow)
                .map_err(|error| Error::Storage(error.to_string()))?;
            let found = references(&document);
            if request.include_dependencies {
                queue.extend(found.workflows.iter().cloned());
            }
            refs.providers.extend(found.providers);
            refs.credentials.extend(found.credentials);
            refs.connectors.extend(found.connectors);
            refs.tables.extend(found.tables);
            refs.skills.extend(found.skills);
            refs.variables.extend(found.variables);
            workflows.insert(id, document);
            if workflows.len() > MAX_WORKFLOWS {
                return Err(Error::Invalid(
                    "a package holds at most 50 workflows".into(),
                ));
            }
        }
        let wanted = |explicit: &[String], used: &BTreeSet<String>| -> BTreeSet<String> {
            let mut all: BTreeSet<String> = explicit.iter().cloned().collect();
            if request.include_dependencies {
                all.extend(used.iter().cloned());
            }
            all
        };
        let prompt_ids: BTreeSet<&String> = request.prompt_ids.iter().collect();
        let prompts: Vec<Value> = self
            .list_prompt_templates(&workspace_id)?
            .into_iter()
            .filter(|prompt| prompt_ids.contains(&prompt.id))
            .map(|prompt| serde_json::to_value(prompt).unwrap_or_default())
            .collect();
        if prompts.len() != prompt_ids.len() {
            return Err(Error::Invalid(
                "a chosen prompt is not in this workspace".into(),
            ));
        }
        let skill_ids = wanted(&request.skill_ids, &refs.skills);
        let skills: Vec<Value> = self
            .list_studio_skills(&Default::default())?
            .into_iter()
            .filter(|skill| skill_ids.contains(&skill.id))
            .map(|skill| serde_json::to_value(skill).unwrap_or_default())
            .collect();
        if let Some(absent) = request
            .skill_ids
            .iter()
            .find(|id| !skills.iter().any(|skill| text(skill, "id") == id.as_str()))
        {
            return Err(Error::Invalid(format!("skill {absent} does not exist")));
        }
        let table_names = wanted(&request.table_names, &refs.tables);
        let tables: Vec<Value> = self
            .list_workspace_tables(Some(&workspace_id))?
            .into_iter()
            .filter(|table| table_names.contains(&table.name))
            .map(|table| json!({ "name": table.name, "description": table.description, "columns": table.columns }))
            .collect();
        if let Some(absent) = request.table_names.iter().find(|name| {
            !tables
                .iter()
                .any(|table| text(table, "name") == name.as_str())
        }) {
            return Err(Error::Invalid(format!(
                "table {absent} is not in this workspace"
            )));
        }
        let workspace_variables = self.list_workspace_variables(&workspace_id)?;
        crate::workspace_vars::require_exportable_variable_rows(
            &workspace_variables,
            |variable| request.include_dependencies && refs.variables.contains(&variable.key),
        )?;
        let variables: Vec<Value> = workspace_variables
            .iter()
            .filter(|variable| request.include_dependencies && refs.variables.contains(&variable.key))
            .map(|variable| json!({ "key": variable.key, "value": variable.value, "description": variable.description }))
            .collect();

        // What the importing instance must provide. Names only, never values.
        let local_providers = self.list_model_providers()?;
        let providers: Vec<Value> = refs
            .providers
            .iter()
            .map(
                |id| match local_providers.iter().find(|provider| &provider.id == id) {
                    Some(provider) => json!({
                        "id": provider.id, "name": provider.name, "kind": provider.kind,
                        "model_tier": provider.classification, "location": provider.locality,
                        "model_id": provider.model_id, "api_key_env": provider.api_key_env,
                    }),
                    None => json!({ "id": id, "name": id, "unknown_at_export": true }),
                },
            )
            .collect();
        let local_credentials = self.list_credential_profiles(Some(&workspace_id))?;
        let credentials: Vec<Value> = refs
            .credentials
            .iter()
            .map(
                |id| match local_credentials.iter().find(|profile| &profile.id == id) {
                    Some(profile) => json!({
                        "id": profile.id, "name": profile.name, "kind": profile.kind,
                        "env_var_name": profile.env_var_name,
                        "secondary_env_var_name": profile.secondary_env_var_name,
                        "base_url": profile.base_url,
                    }),
                    None => json!({ "id": id, "name": id, "unknown_at_export": true }),
                },
            )
            .collect();
        let local_connectors = self.list_mcp_connectors(&Default::default())?;
        let connectors: Vec<Value> = refs
            .connectors
            .iter()
            .map(|id| match local_connectors.iter().find(|connector| &connector.id == id) {
                Some(connector) => json!({
                    "id": connector.id, "name": connector.name, "transport": connector.transport,
                    "endpoint": connector.endpoint, "command": connector.command,
                    "api_key_env": connector.api_key_env,
                }),
                None => json!({ "id": id, "name": id, "unknown_at_export": true }),
            })
            .collect();
        let requirements = json!({
            "providers": providers, "credentials": credentials, "mcp_connectors": connectors,
            "workflows_not_included": missing_workflows,
        });
        let mut package = json!({
            "format": FORMAT,
            "package_version": PACKAGE_VERSION,
            "id": request.id,
            "name": request.name.trim(),
            "version": request.version.as_deref().unwrap_or("1.0.0"),
            "description": request.description.trim(),
            "author": request.author.trim(),
            "created_at": now,
            "contents": {
                "workflows": workflows.into_values().collect::<Vec<_>>(),
                "prompt_templates": prompts,
                "skills": skills,
                "data_tables": tables,
                "variables": variables,
            },
            "env_template": env_template(request.name.trim(), &requirements),
            "requirements": requirements,
        });
        crate::workspace_vars::assert_known_variable_export_hygiene(
            &workspace_variables,
            &package,
        )?;
        package["integrity"] = json!({ "sha256": digest(&package) });
        validate(&package)?;
        Ok(package)
    }

    /// Reports what a package contains, what it needs and how each need can
    /// be met here: this is what the import assistant shows.
    pub fn inspect_package(
        &mut self,
        package: &Value,
        workspace_id: Option<&str>,
    ) -> Result<Value> {
        validate(package)?;
        let workspace_id = crate::studio_workspaces::resolve_workspace_id(workspace_id)?;
        self.require_workspace(&workspace_id)?;
        let present = |name: &str| {
            !name.is_empty() && std::env::var_os(name).is_some_and(|value| !value.is_empty())
        };
        let local_providers = self.list_model_providers()?;
        let providers: Vec<Value> = list(package, "/requirements/providers")
            .iter()
            .map(|need| {
                let id = text(need, "id");
                let same_class = |provider: &&crate::model_providers::ModelProvider| {
                    need.get("model_tier") == serde_json::to_value(provider.classification).ok().as_ref()
                        && need.get("location") == serde_json::to_value(provider.locality).ok().as_ref()
                };
                let available = local_providers
                    .iter()
                    .filter(|provider| provider.enabled)
                    .filter(same_class)
                    .any(|provider| provider.id == id);
                // Candidates keep the model tier (standard/abliterated) and location (local/cloud).
                let candidates: Vec<&str> = local_providers
                    .iter()
                    .filter(|provider| provider.enabled && provider.id != id)
                    .filter(same_class)
                    .map(|provider| provider.id.as_str())
                    .collect();
                json!({
                    "id": id, "name": text(need, "name"), "model_tier": need.get("model_tier"),
                    "location": need.get("location"), "model_id": need.get("model_id"),
                    "api_key_env": need.get("api_key_env"),
                    "status": if available { "available" } else if candidates.is_empty() { "missing" } else { "needs_mapping" },
                    "suggested": if available { Some(id) } else { candidates.first().copied() },
                    "candidates": candidates,
                    "all_local": local_providers.iter().filter(|provider| provider.enabled).map(|provider| provider.id.as_str()).collect::<Vec<_>>(),
                })
            })
            .collect();
        let local_credentials = self.list_credential_profiles(Some(&workspace_id))?;
        let credentials: Vec<Value> = list(package, "/requirements/credentials")
            .iter()
            .map(|need| {
                let id = text(need, "id");
                let kind = text(need, "kind");
                let (status, suggested, candidates) = resource_choices(
                    id,
                    !kind.is_empty(),
                    local_credentials.iter().map(|profile| {
                        (profile.id.as_str(), kind.is_empty() || profile.kind == kind)
                    }),
                );
                json!({
                    "id": id, "name": text(need, "name"), "kind": need.get("kind"),
                    "env_var_name": need.get("env_var_name"),
                    "env_present": present(text(need, "env_var_name")),
                    "status": status,
                    "suggested": suggested,
                    "candidates": candidates,
                })
            })
            .collect();
        let local_connectors = self.list_mcp_connectors(&Default::default())?;
        let connectors: Vec<Value> = list(package, "/requirements/mcp_connectors")
            .iter()
            .map(|need| {
                let id = text(need, "id");
                let transport = text(need, "transport");
                let (status, suggested, candidates) = resource_choices(
                    id,
                    !transport.is_empty(),
                    local_connectors.iter().map(|connector| {
                        let compatible =
                            transport.is_empty() || connector.transport.as_str() == transport;
                        (connector.id.as_str(), connector.enabled && compatible)
                    }),
                );
                json!({
                    "id": id, "name": text(need, "name"), "transport": need.get("transport"),
                    "api_key_env": need.get("api_key_env"),
                    "status": status,
                    "suggested": suggested,
                    "candidates": candidates,
                })
            })
            .collect();
        let mut env: BTreeMap<String, bool> = BTreeMap::new();
        for group in ["providers", "credentials", "mcp_connectors"] {
            for need in list(package, &format!("/requirements/{group}")) {
                for key in ["api_key_env", "env_var_name", "secondary_env_var_name"] {
                    let name = text(need, key);
                    if !name.is_empty() {
                        env.insert(name.to_owned(), present(name));
                    }
                }
            }
        }
        let existing_workflows: Vec<&str> = list(package, "/contents/workflows")
            .iter()
            .map(|workflow| text(workflow, "id"))
            .filter(|id| self.revision(id, None).is_ok())
            .collect();
        let local_tables = self.list_workspace_tables(Some(&workspace_id))?;
        let existing_tables: Vec<&str> = list(package, "/contents/data_tables")
            .iter()
            .map(|table| text(table, "name"))
            .filter(|name| local_tables.iter().any(|table| table.name == *name))
            .collect();
        let count = |pointer: &str| list(package, pointer).len();
        let unresolved = providers
            .iter()
            .chain(&credentials)
            .chain(&connectors)
            .filter(|need| need["status"] != "available")
            .count();
        Ok(json!({
            "package": {
                "id": text(package, "id"), "name": text(package, "name"), "version": text(package, "version"),
                "description": text(package, "description"), "author": text(package, "author"),
                "sha256": package.pointer("/integrity/sha256"),
            },
            "contents": {
                "workflows": list(package, "/contents/workflows").iter().map(|workflow| json!({"id": text(workflow, "id"), "name": text(workflow, "name")})).collect::<Vec<_>>(),
                "prompt_templates": count("/contents/prompt_templates"),
                "skills": count("/contents/skills"),
                "data_tables": count("/contents/data_tables"),
                "variables": count("/contents/variables"),
            },
            "requirements": { "providers": providers, "credentials": credentials, "mcp_connectors": connectors,
                              "env": env.into_iter().map(|(name, set)| json!({"name": name, "present": set})).collect::<Vec<_>>() },
            "conflicts": { "workflows": existing_workflows, "data_tables": existing_tables },
            "ready": unresolved == 0,
            "installed": self.installed_package(&workspace_id, text(package, "id"))?,
        }))
    }

    /// Imports a package, rewriting its workflows to the mapped local
    /// providers, credential profiles and connectors.
    pub fn import_package(
        &mut self,
        request: ImportPackage,
        actor: &str,
        now: i64,
    ) -> Result<Value> {
        let workspace_id =
            crate::studio_workspaces::resolve_workspace_id(request.workspace_id.as_deref())?;
        let inspection = self.inspect_package(&request.package, Some(&workspace_id))?;
        let package = &request.package;
        // A mapping must point at something that exists here.
        let mut warnings = Vec::new();
        // A workflow cannot be saved while it names a model provider that does not exist.
        let mut blocking = Vec::new();
        for (group, map, label) in [
            ("providers", &request.provider_map, "provider"),
            ("credentials", &request.credential_map, "credential profile"),
            ("mcp_connectors", &request.connector_map, "MCP connector"),
        ] {
            let needs = inspection["requirements"][group]
                .as_array()
                .cloned()
                .unwrap_or_default();
            for (from, to) in map {
                let Some(need) = needs.iter().find(|need| need["id"] == json!(from)) else {
                    return Err(Error::Invalid(format!(
                        "the package does not use {label} {from}"
                    )));
                };
                let known = match group {
                    "providers" => need["all_local"]
                        .as_array()
                        .is_some_and(|ids| ids.contains(&json!(to))),
                    _ => {
                        (need["status"] == "available" && from == to)
                            || need["candidates"]
                                .as_array()
                                .is_some_and(|ids| ids.contains(&json!(to)))
                    }
                };
                if !known {
                    let reason = if group == "providers" {
                        "does not exist here"
                    } else {
                        "does not exist here or is incompatible or disabled"
                    };
                    return Err(Error::Invalid(format!(
                        "{label} {to} {reason} (mapping for {from})"
                    )));
                }
            }
            for need in &needs {
                let id = need["id"].as_str().unwrap_or("");
                if need["status"] != "available" && !map.contains_key(id) && group == "providers" {
                    blocking.push(format!(
                        "model provider {id} is not available here: map it to a local provider"
                    ));
                } else if need["status"] == "incompatible" && !map.contains_key(id) {
                    blocking.push(format!(
                        "{label} {id} has an incompatible or unverified local match: map it explicitly"
                    ));
                } else if need["status"] != "available" && !map.contains_key(id) {
                    warnings.push(format!("{label} {id} is not available here and was not mapped; nodes that use it will fail until it exists"));
                }
            }
        }
        if !request.dry_run && !blocking.is_empty() {
            return Err(Error::Invalid(blocking.join("; ")));
        }
        let workflows: Vec<Value> = list(package, "/contents/workflows")
            .iter()
            .cloned()
            .map(|mut workflow| {
                remap(
                    &mut workflow,
                    &request.provider_map,
                    &request.credential_map,
                    &request.connector_map,
                );
                workflow
            })
            .collect();
        let stamp = |items: &[Value]| -> Vec<Value> {
            items
                .iter()
                .cloned()
                .map(|mut item| {
                    if let Some(map) = item.as_object_mut() {
                        map.insert("workspace_id".into(), json!(workspace_id));
                    }
                    item
                })
                .collect()
        };
        let variables: Vec<Value> = list(package, "/contents/variables")
            .iter()
            .map(|variable| {
                json!({ "id": format!("pkg-{}", text(variable, "key").to_ascii_lowercase()).chars().take(64).collect::<String>(),
                        "workspace_id": workspace_id, "key": text(variable, "key"), "value": text(variable, "value"),
                        "description": text(variable, "description"), "created_at": now, "updated_at": now })
            })
            .collect();
        let bundle = json!({
            "bundle_version": crate::workspace_bundle::BUNDLE_VERSION,
            "exported_at": now.to_string(),
            "workspace": self.require_workspace(&workspace_id)?,
            "providers": [], "mcp_connectors": [], "eval_suites": [], "knowledge_documents": [],
            "workflows": workflows,
            "prompt_templates": stamp(list(package, "/contents/prompt_templates")),
            "variables": variables,
            "skills": list(package, "/contents/skills"),
        });
        // Check table definitions and cumulative capacity in both dry run
        // and apply, before the bundle can write anything.
        let existing = self.list_workspace_tables(Some(&workspace_id))?;
        let names = existing.iter().map(|table| table.name.as_str()).collect();
        let (tables, kept) = plan_package_tables(package, &workspace_id, &names)?;
        let summary = self.import_workspace_bundle(
            &workspace_id,
            ImportRequest {
                bundle,
                mode: request.mode,
                dry_run: request.dry_run,
            },
            actor,
            now,
        )?;
        let mut summary =
            serde_json::to_value(summary).map_err(|error| Error::Storage(error.to_string()))?;
        let created = tables.len();
        if !request.dry_run {
            for table in &tables {
                self.create_workspace_table(table)?;
            }
        }
        if created > 0 {
            summary["created"]["data_tables"] = json!(created);
        }
        if kept > 0 {
            summary["skipped"]["data_tables"] = json!(kept);
        }
        let mut all: Vec<Value> = summary["warnings"].as_array().cloned().unwrap_or_default();
        all.extend(warnings.into_iter().map(Value::String));
        summary["warnings"] = json!(all);
        summary["blocking"] = json!(blocking);
        summary["package"] = inspection["package"].clone();
        summary["mapped"] = json!({ "providers": request.provider_map, "credentials": request.credential_map, "mcp_connectors": request.connector_map });
        if !request.dry_run {
            let record = json!({ "contents": inspection["contents"], "created": summary["created"], "updated": summary["updated"] });
            self.connection.execute(
                "INSERT INTO studio_packages(id,workspace_id,name,version,description,author,digest,summary_json,installed_ms,installed_by)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
                 ON CONFLICT(workspace_id,id) DO UPDATE SET name=excluded.name,version=excluded.version,
                    description=excluded.description,author=excluded.author,digest=excluded.digest,
                    summary_json=excluded.summary_json,installed_ms=excluded.installed_ms,installed_by=excluded.installed_by",
                params![text(package, "id"), workspace_id, text(package, "name"), text(package, "version"),
                        text(package, "description"), text(package, "author"),
                        package.pointer("/integrity/sha256").and_then(Value::as_str).unwrap_or(""),
                        record.to_string(), now, actor],
            )?;
        }
        Ok(summary)
    }

    fn read_package(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
        let summary: String = row.get(6)?;
        Ok(json!({
            "id": row.get::<_, String>(0)?, "name": row.get::<_, String>(1)?, "version": row.get::<_, String>(2)?,
            "description": row.get::<_, String>(3)?, "author": row.get::<_, String>(4)?,
            "sha256": row.get::<_, String>(5)?,
            "summary": serde_json::from_str::<Value>(&summary).unwrap_or(Value::Object(Map::new())),
            "installed_at": row.get::<_, i64>(7)?, "installed_by": row.get::<_, String>(8)?,
        }))
    }

    fn installed_package(&self, workspace_id: &str, id: &str) -> Result<Option<Value>> {
        Ok(self
            .connection
            .query_row(
                "SELECT id,name,version,description,author,digest,summary_json,installed_ms,installed_by
                 FROM studio_packages WHERE workspace_id=?1 AND id=?2",
                params![workspace_id, id],
                Self::read_package,
            )
            .optional()?)
    }

    pub fn list_installed_packages(&self, workspace_id: Option<&str>) -> Result<Vec<Value>> {
        let workspace_id = crate::studio_workspaces::resolve_workspace_id(workspace_id)?;
        let mut statement = self.connection.prepare(
            "SELECT id,name,version,description,author,digest,summary_json,installed_ms,installed_by
             FROM studio_packages WHERE workspace_id=?1 ORDER BY name,id",
        )?;
        let rows = statement.query_map([workspace_id], Self::read_package)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Forgets that a package was installed. What it imported stays.
    pub fn forget_installed_package(&mut self, workspace_id: Option<&str>, id: &str) -> Result<()> {
        let workspace_id = crate::studio_workspaces::resolve_workspace_id(workspace_id)?;
        match self.connection.execute(
            "DELETE FROM studio_packages WHERE workspace_id=?1 AND id=?2",
            params![workspace_id, id],
        )? {
            1 => Ok(()),
            _ => Err(Error::NotFound),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workflow() -> Value {
        json!({
            "id": "intake", "name": "Intake", "error_workflow_id": "intake-errors",
            "nodes": [
                {"id": "ask", "kind": "llm", "model": {"provider_id": "cloud-gpt", "fallback_provider_id": "local-llama", "prompt": "Hi {{vars.TEAM_NAME}} and {{vars.REGION}}"}},
                {"id": "route", "kind": "router", "router": {"provider_chain": ["cloud-gpt", "local-abliterated"]}},
                {"id": "call", "kind": "http", "http": {"url": "https://api.example.com/{{input.workflow_id}}", "credential_profile_id": "crm"}},
                {"id": "tool", "kind": "mcp_tool", "mcp_tool": {"connector_id": "files", "tool": "search"}},
                {"id": "rows", "kind": "data_table", "data_table": {"table_name": "leads"}},
                {"id": "child", "kind": "subworkflow", "subworkflow": {"workflow_id": "enrich"}},
                {"id": "agent", "kind": "agent", "agent": {"allowed_skills": ["summarise"], "provider_id": "{{vars.PROVIDER}}"}}
            ]
        })
    }

    #[test]
    fn references_are_found_by_field_and_templated_ids_are_left_alone() {
        let found = references(&workflow());
        let set = |items: &[&str]| {
            items
                .iter()
                .map(|item| (*item).to_owned())
                .collect::<BTreeSet<_>>()
        };
        assert_eq!(
            found.providers,
            set(&["cloud-gpt", "local-abliterated", "local-llama"])
        );
        assert_eq!(found.credentials, set(&["crm"]));
        assert_eq!(found.connectors, set(&["files"]));
        assert_eq!(found.tables, set(&["leads"]));
        assert_eq!(found.workflows, set(&["enrich", "intake-errors"]));
        assert_eq!(found.skills, set(&["summarise"]));
        assert_eq!(found.variables, set(&["PROVIDER", "REGION", "TEAM_NAME"]));
    }

    #[test]
    fn remap_rewrites_only_mapped_provider_credential_and_connector_ids() {
        let mut document = workflow();
        let map = |pairs: &[(&str, &str)]| {
            pairs
                .iter()
                .map(|(from, to)| ((*from).to_owned(), (*to).to_owned()))
                .collect::<BTreeMap<_, _>>()
        };
        remap(
            &mut document,
            &map(&[("cloud-gpt", "my-openai")]),
            &map(&[("crm", "hubspot")]),
            &map(&[("files", "drive")]),
        );
        assert_eq!(document["nodes"][0]["model"]["provider_id"], "my-openai");
        assert_eq!(
            document["nodes"][0]["model"]["fallback_provider_id"],
            "local-llama"
        );
        assert_eq!(
            document["nodes"][1]["router"]["provider_chain"],
            json!(["my-openai", "local-abliterated"])
        );
        assert_eq!(
            document["nodes"][2]["http"]["credential_profile_id"],
            "hubspot"
        );
        assert_eq!(document["nodes"][3]["mcp_tool"]["connector_id"], "drive");
        // Workflow, table and skill references are part of the package and keep their ids.
        assert_eq!(document["nodes"][5]["subworkflow"]["workflow_id"], "enrich");
        assert_eq!(document["id"], "intake");
    }

    fn package() -> Value {
        let mut package = json!({
            "format": FORMAT, "package_version": 1, "id": "demo", "name": "Demo", "version": "1.2.0",
            "contents": {"workflows": []}, "requirements": {"providers": [{"id": "p", "name": "P", "api_key_env": "DEMO_KEY"}]},
        });
        package["integrity"] = json!({"sha256": digest(&package)});
        package
    }

    #[test]
    fn integrity_detects_changes_and_secrets_are_refused() {
        let good = package();
        validate(&good).unwrap();
        // Key order and whitespace do not matter; content does.
        let reparsed: Value =
            serde_json::from_str(&serde_json::to_string_pretty(&good).unwrap()).unwrap();
        validate(&reparsed).unwrap();
        let mut tampered = good.clone();
        tampered["name"] = json!("Demo (patched)");
        assert!(
            validate(&tampered)
                .unwrap_err()
                .to_string()
                .contains("integrity")
        );
        let mut unsigned = good.clone();
        unsigned.as_object_mut().unwrap().remove("integrity");
        assert!(validate(&unsigned).is_err());

        let mut leaky = good.clone();
        leaky["contents"]["workflows"] = json!([{"id": "w", "api_key": "x"}]);
        leaky["integrity"] = json!({"sha256": digest(&leaky)});
        assert!(validate(&leaky).unwrap_err().to_string().contains("secret"));
        let mut wrong = good;
        wrong["format"] = json!("something.else");
        assert!(validate(&wrong).is_err());
    }

    #[test]
    fn provider_requirements_cover_references_and_are_unambiguous() {
        let mut good = package();
        good["contents"]["workflows"] = json!([
            {"model": {"provider_id": "p"}},
            {"router": {"provider_chain": ["p", "q"]}}
        ]);
        good["requirements"]["providers"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id": "q", "unknown_at_export": true}));
        good["integrity"] = json!({"sha256": digest(&good)});
        validate(&good).unwrap();

        for (requirements, message) in [
            (json!([]), "missing from requirements"),
            (json!([{"id": "p"}]), "missing from requirements"),
            (
                json!([{"id": "p"}, {"id": "p"}, {"id": "q"}]),
                "duplicate provider",
            ),
            (json!([{"id": "p"}, {}]), "must have an id"),
            (json!({"id": "p"}), "must be an array"),
        ] {
            let mut bad = good.clone();
            bad["requirements"]["providers"] = requirements;
            bad["integrity"] = json!({"sha256": digest(&bad)});
            assert!(validate(&bad).unwrap_err().to_string().contains(message));
        }
        let mut absent = good;
        absent.as_object_mut().unwrap().remove("requirements");
        absent["integrity"] = json!({"sha256": digest(&absent)});
        assert!(
            validate(&absent)
                .unwrap_err()
                .to_string()
                .contains("missing from requirements")
        );
    }

    #[test]
    fn resource_choices_require_compatible_type_for_automatic_binding() {
        assert_eq!(
            resource_choices("same", true, [("same", false), ("other", true)]),
            ("incompatible", Some("other"), vec!["other"])
        );
        assert_eq!(
            resource_choices("same", true, [("same", true), ("other", true)]),
            ("available", Some("same"), vec!["other"])
        );
        assert_eq!(
            resource_choices("same", false, [("same", true), ("other", true)]),
            ("incompatible", None, vec!["same", "other"])
        );
        assert_eq!(
            resource_choices("missing", true, [("other", false)]),
            ("missing", None, vec![])
        );
    }

    #[test]
    fn credential_and_connector_requirements_cover_references() {
        let mut good = package();
        good["contents"]["workflows"] = json!([
            {"http": {"credential_profile_id": "crm"}},
            {"mcp_tool": {"connector_id": "docs"}}
        ]);
        good["requirements"]["credentials"] = json!([{"id": "crm"}]);
        good["requirements"]["mcp_connectors"] = json!([{"id": "docs"}]);
        good["integrity"] = json!({"sha256": digest(&good)});
        validate(&good).unwrap();

        for (group, label, id) in [
            ("credentials", "credential", "crm"),
            ("mcp_connectors", "MCP connector", "docs"),
        ] {
            for (requirements, message) in [
                (json!([]), format!("workflow {label} reference missing")),
                (
                    json!([{"id": id}, {"id": id}]),
                    format!("duplicate {label}"),
                ),
                (json!([{}]), format!("{label} requirement must have an id")),
                (json!({}), format!("{label} requirements must be an array")),
            ] {
                let mut bad = good.clone();
                bad["requirements"][group] = requirements;
                bad["integrity"] = json!({"sha256": digest(&bad)});
                assert!(
                    validate(&bad)
                        .unwrap_err()
                        .to_string()
                        .contains(message.as_str())
                );
            }
        }
    }

    #[test]
    fn package_table_plan_validates_before_writes() {
        let mut package = package();
        let existing = BTreeSet::from(["kept"]);
        let table = json!({"name":"new", "columns":[{"name":"value", "type":"number"}]});
        package["contents"]["data_tables"] = json!([table.clone()]);
        let (planned, kept) = plan_package_tables(&package, "default", &existing).unwrap();
        assert_eq!(planned.len(), 1);
        assert_eq!(kept, 0);
        package["contents"]["data_tables"] = json!([table.clone(), table]);
        assert!(plan_package_tables(&package, "default", &existing).is_err());
        package["contents"]["data_tables"] = json!([{"name":"bad table", "columns":[]}]);
        assert!(plan_package_tables(&package, "default", &existing).is_err());
        package["contents"]["data_tables"] = json!([{"name":"kept", "columns":null}]);
        let (planned, kept) = plan_package_tables(&package, "default", &existing).unwrap();
        assert!(planned.is_empty());
        assert_eq!(kept, 1);
    }

    #[test]
    fn the_env_template_lists_each_variable_once_without_values() {
        let requirements = json!({
            "providers": [{"name": "OpenAI", "api_key_env": "OPENAI_API_KEY"}, {"name": "Local", "api_key_env": null}],
            "credentials": [{"name": "CRM", "env_var_name": "CRM_TOKEN", "secondary_env_var_name": "CRM_USER"}],
            "mcp_connectors": [{"name": "Docs", "api_key_env": "OPENAI_API_KEY"}],
        });
        let template = env_template("Demo", &requirements);
        assert_eq!(template.matches("OPENAI_API_KEY=").count(), 1);
        assert!(template.contains("CRM_TOKEN=\n") && template.contains("CRM_USER=\n"));
        assert!(
            template
                .lines()
                .filter(|line| !line.starts_with('#'))
                .all(|line| line.ends_with('='))
        );
    }
}
