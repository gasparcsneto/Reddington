//! Portable workspace bundles with strict secret hygiene.
use crate::eval_suites::{EvalSuite, EvalSuiteDraft};
use crate::mcp_connectors::{ConnectorDraft, ConnectorUpdate, McpConnector};
use crate::model::{Error, Publication, Result, Workflow, valid_id};
use crate::model_providers::{
    ModelProvider, ProviderDraft, ProviderUpdate, contains_secret_material,
};
use crate::ports::WorkflowStore;
use crate::prompt_library::{PromptDraft, PromptTemplate, PromptUpdate};
use crate::skill_registry::{SkillDraft, SkillUpdate, StudioSkill};
use crate::sqlite::SqliteStore;
use crate::studio_workspaces::WorkspaceView;
use crate::workspace_knowledge::{DocumentDraft, KnowledgeDocument};
use crate::workspace_vars::{VariableDraft, VariableUpdate, WorkspaceVariable};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

pub const BUNDLE_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkspaceBundle {
    pub bundle_version: u32,
    pub exported_at: String,
    pub workspace: WorkspaceView,
    pub providers: Vec<Value>,
    pub workflows: Vec<Workflow>,
    pub prompt_templates: Vec<PromptTemplate>,
    pub variables: Vec<WorkspaceVariable>,
    pub skills: Vec<StudioSkill>,
    pub mcp_connectors: Vec<Value>,
    pub eval_suites: Vec<EvalSuite>,
    pub knowledge_documents: Vec<KnowledgeDocument>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportMode {
    #[default]
    SkipExisting,
    Overwrite,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportRequest {
    pub bundle: Value,
    #[serde(default)]
    pub mode: ImportMode,
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ImportSummary {
    pub created: BTreeMap<String, u32>,
    pub skipped: BTreeMap<String, u32>,
    pub updated: BTreeMap<String, u32>,
    pub warnings: Vec<String>,
    pub dry_run: bool,
    pub mode: ImportMode,
}

impl ImportSummary {
    fn bump(map: &mut BTreeMap<String, u32>, key: &str) {
        *map.entry(key.to_owned()).or_insert(0) += 1;
    }

    fn created(&mut self, key: &str) {
        Self::bump(&mut self.created, key);
    }

    fn skipped(&mut self, key: &str) {
        Self::bump(&mut self.skipped, key);
    }

    fn updated(&mut self, key: &str) {
        Self::bump(&mut self.updated, key);
    }
}

fn exported_at() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    format!("{secs}")
}

fn sanitize_provider(provider: &ModelProvider) -> Value {
    json!({
        "id": provider.id,
        "name": provider.name,
        "kind": provider.kind,
        "classification": provider.classification,
        "locality": provider.locality,
        "model_id": provider.model_id,
        "base_url": provider.base_url,
        "context_window": provider.context_window,
        "api_key_env": provider.api_key_env,
        "enabled": provider.enabled,
        "builtin": provider.builtin,
        "harness": provider.harness,
    })
}

fn sanitize_connector(connector: &McpConnector) -> Value {
    json!({
        "id": connector.id,
        "name": connector.name,
        "transport": connector.transport,
        "endpoint": connector.endpoint,
        "command": connector.command,
        "api_key_env": connector.api_key_env,
        "tags": connector.tags,
        "enabled": connector.enabled,
    })
}

pub fn assert_secret_hygiene(value: &Value) -> Result<()> {
    scan_secrets(value, "")
}

fn scan_secrets(value: &Value, path: &str) -> Result<()> {
    match value {
        Value::String(text) => {
            if contains_secret_material(text) {
                return Err(Error::Invalid(format!(
                    "bundle contains secret material at {path}"
                )));
            }
            Ok(())
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                scan_secrets(item, &format!("{path}[{index}]"))?;
            }
            Ok(())
        }
        Value::Object(map) => {
            for (key, item) in map {
                let lowered = key.to_ascii_lowercase();
                if matches!(
                    lowered.as_str(),
                    "api_key" | "token" | "secret" | "password" | "authorization" | "bearer"
                ) {
                    return Err(Error::Invalid(format!(
                        "bundle cannot include secret field {key}"
                    )));
                }
                if matches!(
                    lowered.as_str(),
                    "api_key_env" | "auth_env_var" | "secret_env"
                ) {
                    if let Some(name) = item.as_str()
                        && (contains_secret_material(name) || name.contains('='))
                    {
                        return Err(Error::Invalid(
                            "bundle env references must be variable names only".into(),
                        ));
                    }
                    continue;
                }
                scan_secrets(item, &format!("{path}.{key}"))?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn remap_id(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if valid_id(base) && !taken(base) {
        return base.to_owned();
    }
    for index in 2..100 {
        let suffix = format!("-{index}");
        let trimmed: String = base.chars().take(64 - suffix.len()).collect();
        let candidate = format!("{trimmed}{suffix}");
        if valid_id(&candidate) && !taken(&candidate) {
            return candidate;
        }
    }
    format!("imported-{}", base.chars().take(50).collect::<String>())
}

impl SqliteStore {
    pub fn export_workspace_bundle(&mut self, workspace_id: &str) -> Result<WorkspaceBundle> {
        let workspace = self.require_workspace(workspace_id)?;
        let providers = self
            .list_model_providers()?
            .iter()
            .map(sanitize_provider)
            .collect();
        let mut workflows = Vec::new();
        for summary in self.workflows_in_workspace(workspace_id)? {
            workflows.push(self.revision(&summary.id, Some(summary.revision))?.workflow);
        }
        let prompt_templates = self.list_prompt_templates(workspace_id)?;
        let variables = self.list_workspace_variables(workspace_id)?;
        crate::workspace_vars::require_exportable_variable_rows(&variables, |_| true)?;
        let skills = self.list_studio_skills(&Default::default())?;
        let mcp_connectors = self
            .list_mcp_connectors(&Default::default())?
            .iter()
            .map(sanitize_connector)
            .collect();
        let eval_suites = self.list_eval_suites(workspace_id)?;
        let knowledge_documents = self.list_knowledge_documents(workspace_id)?;
        let bundle = WorkspaceBundle {
            bundle_version: BUNDLE_VERSION,
            exported_at: exported_at(),
            workspace,
            providers,
            workflows,
            prompt_templates,
            variables,
            skills,
            mcp_connectors,
            eval_suites,
            knowledge_documents,
        };
        let encoded = serde_json::to_value(&bundle)
            .map_err(|_| Error::Invalid("bundle could not be encoded".into()))?;
        crate::workspace_vars::assert_known_variable_export_hygiene(&bundle.variables, &encoded)?;
        assert_secret_hygiene(&encoded)?;
        Ok(bundle)
    }

    pub fn import_workspace_bundle(
        &mut self,
        workspace_id: &str,
        request: ImportRequest,
        actor: &str,
        now: i64,
    ) -> Result<ImportSummary> {
        self.require_workspace(workspace_id)?;
        if request.bundle.get("bundle_version").and_then(Value::as_u64) != Some(1) {
            return Err(Error::Invalid("bundle_version must be 1".into()));
        }
        assert_secret_hygiene(&request.bundle)?;
        let bundle: WorkspaceBundle = serde_json::from_value(request.bundle.clone())
            .map_err(|error| Error::Invalid(format!("invalid workspace bundle: {error}")))?;
        if bundle.bundle_version != BUNDLE_VERSION {
            return Err(Error::Invalid("bundle_version must be 1".into()));
        }
        if !request.dry_run {
            // The parts are written one after another, each in its own
            // transaction, so a bundle refused halfway used to leave the
            // first half behind. A pass that writes nothing goes first and
            // makes every check the writing pass makes.
            self.import_workspace_bundle(
                workspace_id,
                ImportRequest {
                    bundle: request.bundle.clone(),
                    mode: request.mode,
                    dry_run: true,
                },
                actor,
                now,
            )?;
        }
        let mut summary = ImportSummary {
            dry_run: request.dry_run,
            mode: request.mode,
            ..ImportSummary::default()
        };
        self.import_providers(
            &bundle.providers,
            request.mode,
            request.dry_run,
            actor,
            now,
            &mut summary,
        )?;
        let mut prompt_ids = BTreeMap::new();
        self.import_prompts(
            workspace_id,
            &bundle.prompt_templates,
            request.mode,
            request.dry_run,
            now,
            &mut prompt_ids,
            &mut summary,
        )?;
        self.import_variables(
            workspace_id,
            &bundle.variables,
            request.mode,
            request.dry_run,
            now,
            &mut summary,
        )?;
        self.import_skills(
            &bundle.skills,
            request.mode,
            request.dry_run,
            now,
            &mut summary,
        )?;
        self.import_connectors(
            &bundle.mcp_connectors,
            request.mode,
            request.dry_run,
            now,
            &mut summary,
        )?;
        self.import_evals(
            workspace_id,
            &bundle.eval_suites,
            request.mode,
            request.dry_run,
            now,
            &prompt_ids,
            &bundle
                .providers
                .iter()
                .filter_map(|provider| provider.get("id").and_then(Value::as_str))
                .map(str::to_owned)
                .collect(),
            &mut summary,
        )?;
        self.import_knowledge(
            workspace_id,
            &bundle.knowledge_documents,
            request.mode,
            request.dry_run,
            now,
            &mut summary,
        )?;
        self.import_workflows(
            workspace_id,
            &bundle.workflows,
            request.mode,
            request.dry_run,
            &mut summary,
        )?;
        Ok(summary)
    }

    fn import_providers(
        &mut self,
        providers: &[Value],
        mode: ImportMode,
        dry_run: bool,
        actor: &str,
        now: i64,
        summary: &mut ImportSummary,
    ) -> Result<()> {
        for value in providers {
            let draft: ProviderDraft = serde_json::from_value(json!({
                "id": value.get("id"),
                "name": value.get("name"),
                "kind": value.get("kind"),
                "classification": value.get("classification"),
                "locality": value.get("locality"),
                "model_id": value.get("model_id"),
                "base_url": value.get("base_url"),
                "context_window": value.get("context_window"),
                "api_key_env": value.get("api_key_env"),
                "enabled": value.get("enabled").and_then(Value::as_bool).unwrap_or(true),
                "harness": value.get("harness"),
            }))
            .map_err(|_| Error::Invalid("invalid provider in bundle".into()))?;
            let builtin = value
                .get("builtin")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            match self.model_provider(&draft.id) {
                Ok(existing) => {
                    if existing.builtin || builtin || mode == ImportMode::SkipExisting {
                        summary.skipped("providers");
                    } else if dry_run {
                        summary.updated("providers");
                    } else {
                        self.update_model_provider(
                            &draft.id,
                            ProviderUpdate {
                                expected_revision: existing.revision,
                                name: draft.name,
                                kind: draft.kind,
                                classification: draft.classification,
                                locality: draft.locality,
                                model_id: draft.model_id,
                                base_url: draft.base_url,
                                context_window: draft.context_window,
                                api_key_env: draft.api_key_env,
                                enabled: draft.enabled,
                                harness: draft.harness,
                                input_cost_per_1m: draft.input_cost_per_1m,
                                output_cost_per_1m: draft.output_cost_per_1m,
                            },
                            actor,
                            now,
                        )?;
                        summary.updated("providers");
                    }
                }
                Err(Error::NotFound) => {
                    if dry_run {
                        summary.created("providers");
                    } else {
                        self.create_model_provider(draft, actor, now)?;
                        summary.created("providers");
                    }
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn import_prompts(
        &mut self,
        workspace_id: &str,
        templates: &[PromptTemplate],
        mode: ImportMode,
        dry_run: bool,
        now: i64,
        prompt_ids: &mut BTreeMap<String, String>,
        summary: &mut ImportSummary,
    ) -> Result<()> {
        for template in templates {
            let existing = self.prompt_template(&template.id, workspace_id);
            match existing {
                Ok(_) if mode == ImportMode::SkipExisting => {
                    prompt_ids.insert(template.id.clone(), template.id.clone());
                    summary.skipped("prompt_templates");
                }
                Ok(_) => {
                    prompt_ids.insert(template.id.clone(), template.id.clone());
                    if dry_run {
                        summary.updated("prompt_templates");
                    } else {
                        self.update_prompt_template(
                            &template.id,
                            PromptUpdate {
                                workspace_id: Some(workspace_id.to_owned()),
                                name: template.name.clone(),
                                description: template.description.clone(),
                                system_prompt: template.system_prompt.clone(),
                                user_template: template.user_template.clone(),
                                variables: template.variables.clone(),
                                tags: template.tags.clone(),
                                recommended_profile: template.recommended_profile,
                            },
                            now,
                        )?;
                        summary.updated("prompt_templates");
                    }
                }
                Err(Error::NotFound) => {
                    let target_id = remap_id(&template.id, |id| {
                        self.prompt_template(id, workspace_id).is_ok() || self.prompt_id_taken(id)
                    });
                    if target_id != template.id {
                        summary.warnings.push(format!(
                            "prompt template {} remapped to {target_id}",
                            template.id
                        ));
                    }
                    prompt_ids.insert(template.id.clone(), target_id.clone());
                    if dry_run {
                        summary.created("prompt_templates");
                    } else {
                        self.create_prompt_template(
                            PromptDraft {
                                id: target_id,
                                workspace_id: Some(workspace_id.to_owned()),
                                name: template.name.clone(),
                                description: template.description.clone(),
                                system_prompt: template.system_prompt.clone(),
                                user_template: template.user_template.clone(),
                                variables: template.variables.clone(),
                                tags: template.tags.clone(),
                                recommended_profile: template.recommended_profile,
                            },
                            now,
                        )?;
                        summary.created("prompt_templates");
                    }
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn prompt_id_taken(&self, id: &str) -> bool {
        self.connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM prompt_templates WHERE id=?1)",
                [id],
                |row| row.get::<_, bool>(0),
            )
            .unwrap_or(false)
    }

    fn import_variables(
        &mut self,
        workspace_id: &str,
        variables: &[WorkspaceVariable],
        mode: ImportMode,
        dry_run: bool,
        now: i64,
        summary: &mut ImportSummary,
    ) -> Result<()> {
        for variable in variables {
            if contains_secret_material(&variable.value) {
                return Err(Error::Invalid(
                    "workspace variables cannot include secret material".into(),
                ));
            }
            if !crate::workspace_vars::valid_variable_key(&variable.key) {
                return Err(Error::Invalid(format!(
                    "invalid workspace variable key: {}",
                    variable.key.chars().take(64).collect::<String>()
                )));
            }
            // A workspace holds one variable per key, whatever its id: the
            // bundle's variable is the one with its id or, failing that, the
            // one with its key. Looking by id alone tried to create a second
            // variable with a key already taken.
            let by_id = match self.workspace_variable(&variable.id, workspace_id) {
                Ok(found) => Some(found.id),
                Err(Error::NotFound) => None,
                Err(error) => return Err(error),
            };
            let by_key = self.variable_key_owner(workspace_id, &variable.key);
            let existing = match (by_id, by_key) {
                (Some(id), Some(owner)) if id != owner => {
                    return Err(Error::Conflict(format!(
                        "variable {id} would take the key {}, which variable {owner} holds",
                        variable.key
                    )));
                }
                (Some(id), _) => Ok(id),
                (None, Some(owner)) => Ok(owner),
                (None, None) => Err(Error::NotFound),
            };
            match existing {
                Ok(_) if mode == ImportMode::SkipExisting => summary.skipped("variables"),
                Ok(target) => {
                    if dry_run {
                        summary.updated("variables");
                    } else {
                        self.update_workspace_variable(
                            &target,
                            VariableUpdate {
                                workspace_id: Some(workspace_id.to_owned()),
                                key: variable.key.clone(),
                                value: variable.value.clone(),
                                description: variable.description.clone(),
                            },
                            now,
                        )?;
                        summary.updated("variables");
                    }
                }
                Err(Error::NotFound) => {
                    let target_id = remap_id(&variable.id, |id| self.variable_id_taken(id));
                    if target_id != variable.id {
                        summary
                            .warnings
                            .push(format!("variable {} remapped to {target_id}", variable.id));
                    }
                    if dry_run {
                        summary.created("variables");
                    } else {
                        self.create_workspace_variable(
                            VariableDraft {
                                id: target_id,
                                workspace_id: Some(workspace_id.to_owned()),
                                key: variable.key.clone(),
                                value: variable.value.clone(),
                                description: variable.description.clone(),
                            },
                            now,
                        )?;
                        summary.created("variables");
                    }
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn variable_key_owner(&self, workspace_id: &str, key: &str) -> Option<String> {
        self.connection
            .query_row(
                "SELECT id FROM workspace_variables WHERE workspace_id=?1 AND key=?2",
                [workspace_id, key],
                |row| row.get::<_, String>(0),
            )
            .ok()
    }

    fn variable_id_taken(&self, id: &str) -> bool {
        self.connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM workspace_variables WHERE id=?1)",
                [id],
                |row| row.get::<_, bool>(0),
            )
            .unwrap_or(false)
    }

    fn import_skills(
        &mut self,
        skills: &[StudioSkill],
        mode: ImportMode,
        dry_run: bool,
        now: i64,
        summary: &mut ImportSummary,
    ) -> Result<()> {
        let existing: Vec<_> = self
            .list_studio_skills(&Default::default())?
            .into_iter()
            .map(|skill| skill.id)
            .collect();
        for skill in skills {
            if existing.iter().any(|id| id == &skill.id) {
                if mode == ImportMode::SkipExisting {
                    summary.skipped("skills");
                } else if dry_run {
                    summary.updated("skills");
                } else {
                    self.update_studio_skill(
                        &skill.id,
                        SkillUpdate {
                            name: skill.name.clone(),
                            description: skill.description.clone(),
                            prompt_template: skill.prompt_template.clone(),
                            tags: skill.tags.clone(),
                            preferred_model_class: skill.preferred_model_class,
                            allowed_tool_ids: skill.allowed_tool_ids.clone(),
                            enabled: skill.enabled,
                        },
                        now,
                    )?;
                    summary.updated("skills");
                }
            } else if dry_run {
                summary.created("skills");
            } else {
                self.create_studio_skill(
                    SkillDraft {
                        id: skill.id.clone(),
                        name: skill.name.clone(),
                        description: skill.description.clone(),
                        prompt_template: skill.prompt_template.clone(),
                        tags: skill.tags.clone(),
                        preferred_model_class: skill.preferred_model_class,
                        allowed_tool_ids: skill.allowed_tool_ids.clone(),
                        enabled: skill.enabled,
                    },
                    now,
                )?;
                summary.created("skills");
            }
        }
        Ok(())
    }

    fn import_connectors(
        &mut self,
        connectors: &[Value],
        mode: ImportMode,
        dry_run: bool,
        now: i64,
        summary: &mut ImportSummary,
    ) -> Result<()> {
        let existing: Vec<_> = self
            .list_mcp_connectors(&Default::default())?
            .into_iter()
            .map(|connector| connector.id)
            .collect();
        for value in connectors {
            let draft: ConnectorDraft = serde_json::from_value(value.clone())
                .map_err(|_| Error::Invalid("invalid MCP connector in bundle".into()))?;
            if existing.iter().any(|id| id == &draft.id) {
                if mode == ImportMode::SkipExisting {
                    summary.skipped("mcp_connectors");
                } else if dry_run {
                    summary.updated("mcp_connectors");
                } else {
                    self.update_mcp_connector(
                        &draft.id,
                        ConnectorUpdate {
                            name: draft.name,
                            transport: draft.transport,
                            endpoint: draft.endpoint,
                            command: draft.command,
                            api_key_env: draft.api_key_env,
                            tags: draft.tags,
                            enabled: draft.enabled,
                        },
                        now,
                    )?;
                    summary.updated("mcp_connectors");
                }
            } else if dry_run {
                summary.created("mcp_connectors");
            } else {
                self.create_mcp_connector(draft, now)?;
                summary.created("mcp_connectors");
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn import_evals(
        &mut self,
        workspace_id: &str,
        suites: &[EvalSuite],
        mode: ImportMode,
        dry_run: bool,
        now: i64,
        prompt_ids: &BTreeMap<String, String>,
        providers: &std::collections::BTreeSet<String>,
        summary: &mut ImportSummary,
    ) -> Result<()> {
        for suite in suites {
            let prompt_template_id = suite
                .prompt_template_id
                .as_ref()
                .map(|id| prompt_ids.get(id).cloned().unwrap_or_else(|| id.clone()));
            // Everything creating the suite would refuse is refused here,
            // before the suite it replaces is deleted and before the pass
            // that writes anything at all.
            EvalSuiteDraft {
                id: suite.id.clone(),
                workspace_id: Some(workspace_id.to_owned()),
                name: suite.name.clone(),
                description: suite.description.clone(),
                prompt_template_id: prompt_template_id.clone(),
                cases: suite.cases.clone(),
                target_provider_ids: suite.target_provider_ids.clone(),
            }
            .validate()?;
            if let Some(original) = &suite.prompt_template_id
                && !prompt_ids.contains_key(original)
                && self.prompt_template(original, workspace_id).is_err()
            {
                return Err(Error::Invalid(format!(
                    "eval suite {} uses the prompt template {original}, which is neither in the bundle nor in the workspace",
                    suite.id
                )));
            }
            for provider_id in &suite.target_provider_ids {
                match self.model_provider(provider_id) {
                    Ok(provider) if provider.kind == crate::model_providers::ProviderKind::Acp => {
                        return Err(Error::Invalid(format!(
                            "eval suite {} targets {provider_id}, an ACP provider, which cannot run evaluation suites",
                            suite.id
                        )));
                    }
                    Ok(_) => {}
                    Err(_) if providers.contains(provider_id) => {}
                    Err(_) => {
                        return Err(Error::Invalid(format!(
                            "eval suite {} targets the provider {provider_id}, which is neither in the bundle nor registered",
                            suite.id
                        )));
                    }
                }
            }
            match self.eval_suite(&suite.id, workspace_id) {
                Ok(_) if mode == ImportMode::SkipExisting => summary.skipped("eval_suites"),
                Ok(_) => {
                    if dry_run {
                        summary.updated("eval_suites");
                    } else {
                        self.delete_eval_suite(&suite.id, workspace_id)?;
                        self.create_eval_suite(
                            EvalSuiteDraft {
                                id: suite.id.clone(),
                                workspace_id: Some(workspace_id.to_owned()),
                                name: suite.name.clone(),
                                description: suite.description.clone(),
                                prompt_template_id,
                                cases: suite.cases.clone(),
                                target_provider_ids: suite.target_provider_ids.clone(),
                            },
                            now,
                        )?;
                        summary.updated("eval_suites");
                    }
                }
                Err(Error::NotFound) => {
                    let target_id = remap_id(&suite.id, |id| self.eval_id_taken(id));
                    if target_id != suite.id {
                        summary
                            .warnings
                            .push(format!("eval suite {} remapped to {target_id}", suite.id));
                    }
                    if dry_run {
                        summary.created("eval_suites");
                    } else {
                        self.create_eval_suite(
                            EvalSuiteDraft {
                                id: target_id,
                                workspace_id: Some(workspace_id.to_owned()),
                                name: suite.name.clone(),
                                description: suite.description.clone(),
                                prompt_template_id,
                                cases: suite.cases.clone(),
                                target_provider_ids: suite.target_provider_ids.clone(),
                            },
                            now,
                        )?;
                        summary.created("eval_suites");
                    }
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn eval_id_taken(&self, id: &str) -> bool {
        self.connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM eval_suites WHERE id=?1)",
                [id],
                |row| row.get::<_, bool>(0),
            )
            .unwrap_or(false)
    }

    fn import_knowledge(
        &mut self,
        workspace_id: &str,
        documents: &[KnowledgeDocument],
        mode: ImportMode,
        dry_run: bool,
        now: i64,
        summary: &mut ImportSummary,
    ) -> Result<()> {
        for document in documents {
            // Checked before the document it replaces is deleted.
            DocumentDraft {
                id: Some(document.id.clone()),
                workspace_id: Some(workspace_id.to_owned()),
                title: document.title.clone(),
                content: document.content.clone(),
                tags: document.tags.clone(),
                source_type: Some(document.source_type.clone()),
            }
            .checked()?;
            match self.knowledge_document(&document.id, workspace_id) {
                Ok(_) if mode == ImportMode::SkipExisting => summary.skipped("knowledge_documents"),
                Ok(_) => {
                    if dry_run {
                        summary.updated("knowledge_documents");
                    } else {
                        self.delete_knowledge_document(&document.id, workspace_id)?;
                        self.ingest_knowledge_document(
                            DocumentDraft {
                                id: Some(document.id.clone()),
                                workspace_id: Some(workspace_id.to_owned()),
                                title: document.title.clone(),
                                content: document.content.clone(),
                                tags: document.tags.clone(),
                                source_type: Some(document.source_type.clone()),
                            },
                            now,
                        )?;
                        summary.updated("knowledge_documents");
                    }
                }
                Err(Error::NotFound) => {
                    let target_id = remap_id(&document.id, |id| self.knowledge_id_taken(id));
                    if target_id != document.id {
                        summary.warnings.push(format!(
                            "knowledge document {} remapped to {target_id}",
                            document.id
                        ));
                    }
                    if dry_run {
                        summary.created("knowledge_documents");
                    } else {
                        self.ingest_knowledge_document(
                            DocumentDraft {
                                id: Some(target_id),
                                workspace_id: Some(workspace_id.to_owned()),
                                title: document.title.clone(),
                                content: document.content.clone(),
                                tags: document.tags.clone(),
                                source_type: Some(document.source_type.clone()),
                            },
                            now,
                        )?;
                        summary.created("knowledge_documents");
                    }
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn knowledge_id_taken(&self, id: &str) -> bool {
        self.connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM knowledge_documents WHERE id=?1)",
                [id],
                |row| row.get::<_, bool>(0),
            )
            .unwrap_or(false)
    }

    fn import_workflows(
        &mut self,
        workspace_id: &str,
        workflows: &[Workflow],
        mode: ImportMode,
        dry_run: bool,
        summary: &mut ImportSummary,
    ) -> Result<()> {
        // A workflow whose id belongs to another workspace is imported under
        // a new id. The bundle's other workflows that call it, as a
        // sub-workflow or as their error workflow, are pointed at the new id:
        // left alone they would call the other workspace's workflow.
        let mut renamed = BTreeMap::new();
        for workflow in workflows {
            if matches!(self.workflow_workspace_id(&workflow.id), Ok(owner) if owner != workspace_id)
            {
                let taken = |id: &str| {
                    self.workflow_workspace_id(id).is_ok()
                        || renamed.values().any(|used: &String| used == id)
                };
                let target = remap_id(&workflow.id, taken);
                renamed.insert(workflow.id.clone(), target);
            }
        }
        for workflow in workflows {
            let mut next = workflow.clone();
            let mut repointed = 0;
            if let Some(target) = next
                .error_workflow_id
                .as_ref()
                .and_then(|id| renamed.get(id))
            {
                next.error_workflow_id = Some(target.clone());
                repointed += 1;
            }
            for node in &mut next.nodes {
                if let Some(binding) = node.subworkflow.as_mut()
                    && let Some(target) = renamed.get(&binding.workflow_id)
                {
                    binding.workflow_id = target.clone();
                    repointed += 1;
                }
            }
            if repointed > 0 {
                summary.warnings.push(format!(
                    "workflow {}: {repointed} reference(s) to renamed workflows now point at their new ids",
                    next.id
                ));
            }
            next.validate_manual()?;
            match self.workflow_workspace_id(&next.id) {
                Ok(owner) if owner == workspace_id && mode == ImportMode::SkipExisting => {
                    summary.skipped("workflows");
                }
                Ok(owner) if owner == workspace_id => {
                    if dry_run {
                        summary.updated("workflows");
                    } else {
                        let current = self.revision(&next.id, None)?;
                        WorkflowStore::publish(
                            self,
                            Publication {
                                workflow: next,
                                expected_revision: Some(current.revision),
                                version_note: Some("Imported workspace bundle".into()),
                            },
                        )?;
                        summary.updated("workflows");
                    }
                }
                Ok(_) => {
                    let remapped = renamed.get(&next.id).cloned().unwrap_or_else(|| {
                        remap_id(&next.id, |id| self.workflow_workspace_id(id).is_ok())
                    });
                    summary
                        .warnings
                        .push(format!("workflow {} remapped to {remapped}", next.id));
                    next.id = remapped;
                    if dry_run {
                        summary.created("workflows");
                    } else {
                        let saved = WorkflowStore::publish(
                            self,
                            Publication {
                                workflow: next,
                                expected_revision: None,
                                version_note: Some("Imported workspace bundle".into()),
                            },
                        )?;
                        self.assign_workflow_workspace(&saved.workflow.id, workspace_id)?;
                        summary.created("workflows");
                    }
                }
                Err(Error::NotFound) => {
                    if dry_run {
                        summary.created("workflows");
                    } else {
                        let saved = WorkflowStore::publish(
                            self,
                            Publication {
                                workflow: next,
                                expected_revision: None,
                                version_note: Some("Imported workspace bundle".into()),
                            },
                        )?;
                        self.assign_workflow_workspace(&saved.workflow.id, workspace_id)?;
                        summary.created("workflows");
                    }
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}
