//! Schema-16 multi-agent crew / team orchestration node.
use crate::model::{Error, Node, NodeKind, Payload, Result, valid_id, valid_text};
use crate::model_providers::{ModelBinding, ProviderKind, contains_secret_material};
use crate::ports::ExecutionQueue;
use crate::sqlite::SqliteStore;
use crate::workflow_model::{self, DispatchRequest};
use crate::workflow_resilience::redact_summary;
use crate::workspace_vars::{interpolate, vars_for_run_tx};
use rusqlite::Transaction;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub const IR_VERSION: u32 = 16;
pub const MIN_MEMBERS: usize = 2;
pub const MAX_MEMBERS: usize = 8;
const MAX_NAME: usize = 80;
const MAX_ROLE: usize = 80;
const MAX_PROMPT: usize = 4_096;
const MAX_TURN: usize = 2_000;
const DEFAULT_ROUNDS: u8 = 2;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CrewMode {
    #[default]
    Sequential,
    ParallelMerge,
    Debate,
}

impl CrewMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sequential => "sequential",
            Self::ParallelMerge => "parallel_merge",
            Self::Debate => "debate",
        }
    }

    pub fn badge(self) -> &'static str {
        match self {
            Self::Sequential => "SEQUENTIAL",
            Self::ParallelMerge => "PARALLEL",
            Self::Debate => "DEBATE",
        }
    }
}

fn default_rounds() -> u8 {
    DEFAULT_ROUNDS
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CrewMember {
    pub id: String,
    pub name: String,
    pub role: String,
    pub provider_id: String,
    pub system_prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_id: Option<String>,
}

impl CrewMember {
    pub fn validate(&self) -> Result<()> {
        if !valid_id(&self.id) {
            return Err(Error::Invalid("invalid crew member id".into()));
        }
        if !valid_text(&self.name, MAX_NAME, false) || contains_secret_material(&self.name) {
            return Err(Error::Invalid("invalid crew member name".into()));
        }
        if !valid_text(&self.role, MAX_ROLE, false) || contains_secret_material(&self.role) {
            return Err(Error::Invalid("invalid crew member role".into()));
        }
        if !valid_id(&self.provider_id) {
            return Err(Error::Invalid("invalid crew member provider id".into()));
        }
        if !valid_text(&self.system_prompt, MAX_PROMPT, true)
            || contains_secret_material(&self.system_prompt)
        {
            return Err(Error::Invalid("invalid crew member system prompt".into()));
        }
        if self
            .skill_id
            .as_deref()
            .is_some_and(|skill| !valid_id(skill))
        {
            return Err(Error::Invalid("invalid crew member skill id".into()));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CrewBinding {
    #[serde(default)]
    pub mode: CrewMode,
    pub members: Vec<CrewMember>,
    pub task_prompt: String,
    #[serde(default = "default_rounds")]
    pub rounds: u8,
}

impl CrewBinding {
    pub fn validate(&self) -> Result<()> {
        if !(MIN_MEMBERS..=MAX_MEMBERS).contains(&self.members.len()) {
            return Err(Error::Invalid("crew nodes require 2 to 8 members".into()));
        }
        if !(1..=3).contains(&self.rounds) {
            return Err(Error::Invalid("crew rounds must be from 1 to 3".into()));
        }
        if !valid_text(&self.task_prompt, MAX_PROMPT, true)
            || contains_secret_material(&self.task_prompt)
        {
            return Err(Error::Invalid("invalid crew task prompt".into()));
        }
        let mut ids = BTreeSet::new();
        for member in &self.members {
            member.validate()?;
            if !ids.insert(member.id.as_str()) {
                return Err(Error::Invalid("duplicate crew member id".into()));
            }
        }
        Ok(())
    }

    pub fn synthesizer_index(&self) -> usize {
        self.members
            .iter()
            .position(|member| {
                let role = member.role.to_ascii_lowercase();
                role.contains("synth") || role.contains("lead")
            })
            .unwrap_or(self.members.len().saturating_sub(1))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CrewTurn {
    pub turn: usize,
    pub round: u8,
    pub member_id: String,
    pub name: String,
    pub role: String,
    pub provider_id: String,
    pub from: String,
    pub to: String,
    pub content: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub planned: bool,
}

pub fn lease_calls(node: &Node) -> i64 {
    let Some(binding) = node.crew.as_ref() else {
        return 1;
    };
    let members = binding.members.len() as i64;
    match binding.mode {
        CrewMode::Sequential | CrewMode::ParallelMerge => members.max(1),
        CrewMode::Debate => members
            .saturating_mul(i64::from(binding.rounds).saturating_add(2))
            .max(1),
    }
}

fn payload_text(input: &Payload) -> String {
    for key in [
        "prompt",
        "content",
        "summary",
        "reply",
        "text",
        "final_output",
    ] {
        if let Some(Value::String(text)) = input.get(key)
            && !text.trim().is_empty()
        {
            return text.clone();
        }
    }
    serde_json::to_string(input).unwrap_or_default()
}

fn clip(text: &str) -> String {
    let redacted = redact_summary(text);
    redacted.chars().take(MAX_TURN).collect()
}

fn interpolate_task(
    template: &str,
    vars: &std::collections::BTreeMap<String, String>,
    input: &Payload,
) -> Result<String> {
    interpolate(template, vars, input)
}

pub fn planned_output(node: &Node, mut input: Payload, task: &str) -> Result<Payload> {
    let binding = node
        .crew
        .as_ref()
        .ok_or_else(|| Error::Invalid("crew nodes require a crew binding".into()))?;
    binding.validate()?;
    let transcript = planned_transcript(binding, task);
    let members_ran: Vec<String> = binding
        .members
        .iter()
        .map(|member| member.id.clone())
        .collect();
    let final_output = transcript
        .last()
        .map(|turn| turn.content.clone())
        .unwrap_or_else(|| format!("[plan] crew {}", binding.mode.as_str()));
    write_output(
        &mut input,
        binding,
        transcript,
        members_ran,
        &final_output,
        true,
    )?;
    Ok(input)
}

fn planned_transcript(binding: &CrewBinding, task: &str) -> Vec<CrewTurn> {
    let mut transcript = Vec::new();
    let mut turn = 1usize;
    match binding.mode {
        CrewMode::Sequential => {
            let mut prior = "input".to_string();
            for (index, member) in binding.members.iter().enumerate() {
                let next = binding
                    .members
                    .get(index + 1)
                    .map(|item| item.id.clone())
                    .unwrap_or_else(|| "output".into());
                transcript.push(plan_turn(
                    turn,
                    0,
                    member,
                    &prior,
                    &next,
                    &format!(
                        "[plan] {} ({}) would run {} on {} with task: {}",
                        member.name,
                        member.role,
                        binding.mode.as_str(),
                        member.provider_id,
                        clip(task)
                    ),
                ));
                prior = member.id.clone();
                turn += 1;
            }
        }
        CrewMode::ParallelMerge => {
            let synth = binding.synthesizer_index();
            for (index, member) in binding.members.iter().enumerate() {
                if index == synth {
                    continue;
                }
                transcript.push(plan_turn(
                    turn,
                    0,
                    member,
                    "input",
                    &binding.members[synth].id,
                    &format!(
                        "[plan] {} ({}) would run in parallel on {}: {}",
                        member.name,
                        member.role,
                        member.provider_id,
                        clip(task)
                    ),
                ));
                turn += 1;
            }
            let synthesizer = &binding.members[synth];
            transcript.push(plan_turn(
                turn,
                0,
                synthesizer,
                "members",
                "output",
                &format!(
                    "[plan] {} ({}) would merge parallel member outputs on {}",
                    synthesizer.name, synthesizer.role, synthesizer.provider_id
                ),
            ));
        }
        CrewMode::Debate => {
            for (index, member) in binding.members.iter().enumerate() {
                let next = binding
                    .members
                    .get(index + 1)
                    .map(|item| item.id.as_str())
                    .unwrap_or("debate");
                transcript.push(plan_turn(
                    turn,
                    0,
                    member,
                    "input",
                    next,
                    &format!(
                        "[plan] {} ({}) would open the debate on {}: {}",
                        member.name,
                        member.role,
                        member.provider_id,
                        clip(task)
                    ),
                ));
                turn += 1;
            }
            for round in 1..=binding.rounds {
                for member in &binding.members {
                    transcript.push(plan_turn(
                        turn,
                        round,
                        member,
                        member.id.as_str(),
                        "debate",
                        &format!(
                            "[plan] {} ({}) would critique round {round} on {}",
                            member.name, member.role, member.provider_id
                        ),
                    ));
                    turn += 1;
                }
            }
            let synth = binding.synthesizer_index();
            let synthesizer = &binding.members[synth];
            transcript.push(plan_turn(
                turn,
                binding.rounds,
                synthesizer,
                "debate",
                "output",
                &format!(
                    "[plan] {} ({}) would synthesize the debate on {}",
                    synthesizer.name, synthesizer.role, synthesizer.provider_id
                ),
            ));
        }
    }
    transcript
}

fn plan_turn(
    turn: usize,
    round: u8,
    member: &CrewMember,
    from: &str,
    to: &str,
    content: &str,
) -> CrewTurn {
    CrewTurn {
        turn,
        round,
        member_id: member.id.clone(),
        name: member.name.clone(),
        role: member.role.clone(),
        provider_id: member.provider_id.clone(),
        from: from.into(),
        to: to.into(),
        content: clip(content),
        status: "planned".into(),
        planned: true,
    }
}

pub fn planned_crew_tx(
    tx: &Transaction<'_>,
    node: &Node,
    input: Payload,
    run: i64,
) -> Result<Payload> {
    let binding = node
        .crew
        .as_ref()
        .ok_or_else(|| Error::Invalid("crew nodes require a crew binding".into()))?;
    let vars = vars_for_run_tx(tx, run)?;
    let task = interpolate_task(&binding.task_prompt, &vars, &input)?;
    planned_output(node, input, task.trim())
}

fn write_output(
    input: &mut Payload,
    binding: &CrewBinding,
    transcript: Vec<CrewTurn>,
    members_ran: Vec<String>,
    final_output: &str,
    planned: bool,
) -> Result<()> {
    let handoffs = transcript.len();
    input.insert("kind".into(), json!("crew"));
    input.insert("mode".into(), json!(binding.mode.as_str()));
    input.insert(
        "transcript".into(),
        serde_json::to_value(&transcript).unwrap_or(json!([])),
    );
    input.insert("final_output".into(), Value::String(clip(final_output)));
    input.insert("reply".into(), Value::String(clip(final_output)));
    input.insert("members_ran".into(), json!(members_ran));
    input.insert("handoffs".into(), json!(handoffs));
    input.insert("rounds".into(), json!(binding.rounds));
    if planned {
        input.insert("planned".into(), Value::Bool(true));
    }
    redact_payload(input);
    crate::model::validate_payload(input)?;
    Ok(())
}

fn redact_payload(payload: &mut Payload) {
    for value in payload.values_mut() {
        redact_value(value);
    }
}

fn redact_value(value: &mut Value) {
    match value {
        Value::String(text) if contains_secret_material(text) => {
            *text = "[redacted]".into();
        }
        Value::Array(items) => {
            for item in items {
                redact_value(item);
            }
        }
        Value::Object(map) => {
            for (key, item) in map.iter_mut() {
                if contains_secret_material(key) {
                    *item = Value::String("[redacted]".into());
                } else {
                    redact_value(item);
                }
            }
        }
        _ => {}
    }
}

fn synthetic_llm(node: &Node, member: &CrewMember, prompt: &str) -> Node {
    let mut llm = node.clone();
    llm.kind = NodeKind::Llm;
    llm.crew = None;
    llm.compare = None;
    llm.agent = None;
    llm.agent_id = None;
    llm.knowledge = None;
    llm.model = Some(ModelBinding {
        provider_id: member.provider_id.clone(),
        model_id: None,
        skill_id: member.skill_id.clone(),
        prompt: Some(prompt.to_owned()),
        prompt_path: None,
        output_field: Some("reply".into()),
    });
    llm
}

fn member_prompt(
    member: &CrewMember,
    task: &str,
    original: &str,
    prior: Option<&str>,
    transcript: &[CrewTurn],
    instruction: &str,
) -> String {
    let mut parts = vec![
        format!("You are {} ({}).", member.name, member.role),
        member.system_prompt.clone(),
        instruction.to_owned(),
        format!("Original task:\n{task}"),
        format!("Original input:\n{original}"),
    ];
    if let Some(prior) = prior.filter(|text| !text.trim().is_empty()) {
        parts.push(format!("Previous member output:\n{prior}"));
    }
    if !transcript.is_empty() {
        let history = transcript
            .iter()
            .map(|turn| {
                format!(
                    "Turn {} · {} ({}): {}",
                    turn.turn, turn.name, turn.role, turn.content
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        parts.push(format!("Team transcript so far:\n{history}"));
    }
    parts.join("\n\n")
}

pub fn offline_reply(member: &CrewMember, reason: &str) -> String {
    clip(&format!(
        "{} ({}) could not reach provider {}: {reason}",
        member.name, member.role, member.provider_id
    ))
}

impl SqliteStore {
    pub(crate) fn validate_workflow_crew(&self, workflow: &crate::model::Workflow) -> Result<()> {
        if workflow.schema_version < IR_VERSION {
            if workflow
                .nodes
                .iter()
                .any(|node| node.kind == NodeKind::Crew || node.crew.is_some())
            {
                return Err(Error::Invalid(
                    "crew nodes require workflow schema_version 16".into(),
                ));
            }
            return Ok(());
        }
        for node in &workflow.nodes {
            if node.kind != NodeKind::Crew {
                continue;
            }
            let binding = node
                .crew
                .as_ref()
                .ok_or_else(|| Error::Invalid("crew nodes require a crew binding".into()))?;
            binding.validate()?;
            for member in &binding.members {
                let provider = self.model_provider(&member.provider_id)?;
                if !provider.enabled {
                    return Err(Error::Invalid(format!(
                        "model provider {} is disabled",
                        provider.id
                    )));
                }
                if provider.kind == ProviderKind::Acp {
                    return Err(Error::Invalid(
                        "ACP providers cannot run crew members yet".into(),
                    ));
                }
                if let Some(skill_id) = &member.skill_id
                    && self.published_skill_markdown(skill_id)?.is_none()
                {
                    return Err(Error::Invalid("published skill is required".into()));
                }
            }
        }
        Ok(())
    }

    pub fn prepare_crew_member(
        &self,
        node: &Node,
        member: &CrewMember,
        prompt: &str,
        input: &Payload,
    ) -> Result<DispatchRequest> {
        let llm = synthetic_llm(node, member, prompt);
        workflow_model::prepare(self, &llm, input)
    }

    pub fn bind_crew_template_providers(
        &self,
        workflow: &mut crate::model::Workflow,
    ) -> Result<()> {
        let providers = self.list_model_providers()?;
        let enabled: Vec<_> = providers
            .iter()
            .filter(|provider| provider.enabled)
            .collect();
        let standard = enabled
            .iter()
            .find(|provider| {
                provider.classification == crate::model_providers::Classification::Standard
                    && !provider.builtin
            })
            .or_else(|| {
                enabled.iter().find(|provider| {
                    provider.classification == crate::model_providers::Classification::Standard
                })
            })
            .map(|provider| provider.id.clone())
            .unwrap_or_else(|| "llama-local".into());
        let abliterated = enabled
            .iter()
            .find(|provider| {
                provider.classification == crate::model_providers::Classification::Abliterated
            })
            .map(|provider| provider.id.clone())
            .unwrap_or_else(|| standard.clone());
        for node in &mut workflow.nodes {
            let Some(binding) = node.crew.as_mut() else {
                continue;
            };
            for member in &mut binding.members {
                let role = member.role.to_ascii_lowercase();
                member.provider_id = if role.contains("critic") || role.contains("red") {
                    abliterated.clone()
                } else {
                    standard.clone()
                };
            }
        }
        Ok(())
    }

    pub fn crew_task(&self, workflow_id: &str, node: &Node, input: &Payload) -> Result<String> {
        let binding = node
            .crew
            .as_ref()
            .ok_or_else(|| Error::Invalid("crew nodes require a crew binding".into()))?;
        let task = self.interpolate_workflow_text(workflow_id, &binding.task_prompt, input)?;
        if task.trim().is_empty() {
            Ok(payload_text(input))
        } else {
            Ok(task)
        }
    }

    pub fn record_crew_handoff(
        &mut self,
        run_id: i64,
        node_id: &str,
        member_id: &str,
        preview: &str,
        now: i64,
    ) -> Result<()> {
        let preview = clip(preview);
        self.connection.execute(
            "INSERT INTO events(run_id,node_id,kind,time_ms,operator,decision)
             VALUES(?1,?2,'step.crew_handoff',?3,?4,?5)",
            rusqlite::params![run_id, node_id, now, member_id, preview],
        )?;
        Ok(())
    }

    pub fn finish_crew(
        &mut self,
        claim: &crate::model::Claim,
        binding: &CrewBinding,
        transcript: Vec<CrewTurn>,
        members_ran: Vec<String>,
        final_output: &str,
        now: i64,
    ) -> Result<()> {
        let mut output = claim.input.clone();
        write_output(
            &mut output,
            binding,
            transcript,
            members_ran,
            final_output,
            false,
        )?;
        if let Ok(steps) = self.list_agent_steps(claim.run_id, Some(&claim.node.id)) {
            let _ = crate::sqlite::SqliteStore::attach_agent_steps(&mut output, &steps.steps);
        }
        self.finish(claim, &output, now)
    }
}

pub fn sequential_prompt(
    member: &CrewMember,
    task: &str,
    original: &str,
    prior: Option<&str>,
    transcript: &[CrewTurn],
) -> String {
    member_prompt(
        member,
        task,
        original,
        prior,
        transcript,
        "Continue the crew task. Use the original input and the previous member output.",
    )
}

pub fn parallel_prompt(member: &CrewMember, task: &str, original: &str) -> String {
    member_prompt(
        member,
        task,
        original,
        None,
        &[],
        "Work independently on the original input. Other members are running in parallel.",
    )
}

pub fn merge_prompt(
    member: &CrewMember,
    task: &str,
    original: &str,
    transcript: &[CrewTurn],
) -> String {
    member_prompt(
        member,
        task,
        original,
        None,
        transcript,
        "Synthesize the parallel member outputs into one final answer.",
    )
}

pub fn debate_open_prompt(member: &CrewMember, task: &str, original: &str) -> String {
    member_prompt(
        member,
        task,
        original,
        None,
        &[],
        "Open the debate with your position on the original task.",
    )
}

pub fn debate_critique_prompt(
    member: &CrewMember,
    task: &str,
    original: &str,
    transcript: &[CrewTurn],
    round: u8,
) -> String {
    member_prompt(
        member,
        task,
        original,
        None,
        transcript,
        &format!("Debate round {round}: critique the other members and rebut their points."),
    )
}

pub fn debate_synth_prompt(
    member: &CrewMember,
    task: &str,
    original: &str,
    transcript: &[CrewTurn],
) -> String {
    member_prompt(
        member,
        task,
        original,
        None,
        transcript,
        "Synthesize the debate into a final answer.",
    )
}

pub fn turn_from_reply(
    turn: usize,
    round: u8,
    member: &CrewMember,
    from: &str,
    to: &str,
    reply: std::result::Result<String, String>,
) -> CrewTurn {
    match reply {
        Ok(content) => CrewTurn {
            turn,
            round,
            member_id: member.id.clone(),
            name: member.name.clone(),
            role: member.role.clone(),
            provider_id: member.provider_id.clone(),
            from: from.into(),
            to: to.into(),
            content: clip(&content),
            status: "ok".into(),
            planned: false,
        },
        Err(reason) => CrewTurn {
            turn,
            round,
            member_id: member.id.clone(),
            name: member.name.clone(),
            role: member.role.clone(),
            provider_id: member.provider_id.clone(),
            from: from.into(),
            to: to.into(),
            content: offline_reply(member, &reason),
            status: "error".into(),
            planned: false,
        },
    }
}

pub fn original_input_text(input: &Payload) -> String {
    payload_text(input)
}

pub fn research_crew_template() -> crate::workflow_resilience::WorkflowTemplate {
    let workflow: crate::model::Workflow = serde_json::from_value(json!({
        "schema_version": 16,
        "id": "multi-agent-research-critique-crew",
        "name": "Multi-Agent Research & Critique Crew",
        "permission_mode": "auto",
        "nodes": [
            {"id":"start","kind":"trigger","trigger":{"trigger_type":"manual"},"position":{"x":40,"y":150}},
            {"id":"crew","kind":"crew","crew":{
                "mode":"sequential",
                "rounds":2,
                "task_prompt":"Research and critique: {{input.prompt}}",
                "members":[
                    {
                        "id":"researcher",
                        "name":"Researcher",
                        "role":"Researcher",
                        "provider_id":"llama-local",
                        "system_prompt":"Gather facts, cite uncertainties, and write a structured brief."
                    },
                    {
                        "id":"critic",
                        "name":"Red-Team Critic",
                        "role":"Critic",
                        "provider_id":"llama-local",
                        "system_prompt":"Challenge assumptions, find gaps, and red-team the research brief."
                    },
                    {
                        "id":"synthesizer",
                        "name":"Synthesizer",
                        "role":"Synthesizer",
                        "provider_id":"llama-local",
                        "system_prompt":"Merge the research and critique into a clear final answer."
                    }
                ]
            },"position":{"x":280,"y":140}}
        ],
        "edges": [
            {"from":"start","from_port":"main","to":"crew","to_port":"main"}
        ]
    }))
    .expect("crew template");
    crate::workflow_resilience::WorkflowTemplate {
        id: "multi-agent-research-critique-crew".into(),
        name: "Multi-Agent Research & Critique Crew".into(),
        summary: "Runs a standard Researcher, an abliterated Red-Team Critic, and a standard Synthesizer as a schema-16 crew.".into(),
        schema_version: 16,
        workflow,
        supporting: Vec::new(),
    }
}

pub async fn dispatch_member(request: &DispatchRequest) -> std::result::Result<String, String> {
    if !request.provider.enabled {
        return Err("provider is disabled or unreachable".into());
    }
    workflow_model::dispatch(request)
        .await
        .map_err(|_| "provider is unreachable".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Workflow;

    fn sample() -> Workflow {
        serde_json::from_value(json!({
            "schema_version": 16,
            "id": "crew-demo",
            "name": "Crew demo",
            "nodes": [
                {"id":"start","kind":"manual"},
                {"id":"team","kind":"crew","crew":{
                    "mode":"debate",
                    "rounds":2,
                    "task_prompt":"{{input.prompt}}",
                    "members":[
                        {"id":"researcher","name":"Researcher","role":"Researcher","provider_id":"llama-local","system_prompt":"Research."},
                        {"id":"critic","name":"Critic","role":"Critic","provider_id":"llama-local","system_prompt":"Critique."},
                        {"id":"synthesizer","name":"Synthesizer","role":"Synthesizer","provider_id":"llama-local","system_prompt":"Synthesize."}
                    ]
                }}
            ],
            "edges":[{"from":"start","from_port":"main","to":"team","to_port":"main"}]
        }))
        .unwrap()
    }

    #[test]
    fn crew_nodes_require_schema_sixteen() {
        let workflow = sample();
        workflow.validate_manual().unwrap();
        let mut legacy = workflow.clone();
        legacy.schema_version = 15;
        assert!(legacy.validate_manual().is_err());
    }

    #[test]
    fn plan_mode_builds_ordered_debate_transcript() {
        let workflow = sample();
        let node = workflow.node("team").unwrap();
        let input = json!({"prompt":"offline crew"})
            .as_object()
            .unwrap()
            .clone();
        let output = planned_output(node, input, "offline crew").unwrap();
        assert_eq!(output["kind"], json!("crew"));
        assert_eq!(output["mode"], json!("debate"));
        assert_eq!(output["planned"], json!(true));
        let transcript = output["transcript"].as_array().unwrap();
        assert!(transcript.len() >= 7);
        assert_eq!(transcript[0]["member_id"], json!("researcher"));
        assert_eq!(transcript[1]["member_id"], json!("critic"));
        assert!(output["final_output"].as_str().unwrap().contains("[plan]"));
        assert_eq!(output["members_ran"].as_array().unwrap().len(), 3);
    }
}
