//! Schema-21 visual policy and PII `guardrail` nodes.
use crate::model::{Error, Node, NodeKind, Payload, Result, Workflow, valid_text};
use crate::model_providers::contains_secret_material;
use crate::ports::{ExecutionQueue, Failure, WorkflowStore};
use crate::sqlite::SqliteStore;
use crate::workflow_resilience::redact_summary;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::time::Instant;

pub const IR_VERSION: u32 = 21;
const MAX_PATTERNS: usize = 32;
const MAX_PATTERN: usize = 256;
const MAX_LENGTH_CAP: u32 = 65_536;
/// Steps one starting position may take, and a whole scan may take. A scan
/// that runs out is an error, which fails the step: text that was not fully
/// checked is never passed on as if it had been.
const REGEX_STEP_LIMIT: usize = 20_000;
const REGEX_SCAN_LIMIT: usize = 4_000_000;
const MAX_FILTERED_TEXT: usize = 8_192;
const MAX_TEXT: usize = 65_536;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuardrailAction {
    #[default]
    Redact,
    Flag,
    Block,
}

impl GuardrailAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Redact => "redact",
            Self::Flag => "flag",
            Self::Block => "block",
        }
    }

    pub fn badge(self) -> &'static str {
        match self {
            Self::Redact => "REDACT",
            Self::Flag => "FLAG",
            Self::Block => "BLOCK",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuardrailBinding {
    #[serde(default = "default_true")]
    pub redact_pii: bool,
    #[serde(default)]
    pub blocked_patterns: Vec<String>,
    #[serde(default)]
    pub required_patterns: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_length: Option<u32>,
    #[serde(default)]
    pub action: GuardrailAction,
}

fn default_true() -> bool {
    true
}

impl Default for GuardrailBinding {
    fn default() -> Self {
        Self {
            redact_pii: true,
            blocked_patterns: Vec::new(),
            required_patterns: Vec::new(),
            max_length: None,
            action: GuardrailAction::Redact,
        }
    }
}

impl GuardrailBinding {
    pub fn validate(&self) -> Result<()> {
        if self.blocked_patterns.len() > MAX_PATTERNS || self.required_patterns.len() > MAX_PATTERNS
        {
            return Err(Error::Invalid(
                "guardrail patterns are limited to 32 entries".into(),
            ));
        }
        for pattern in self
            .blocked_patterns
            .iter()
            .chain(self.required_patterns.iter())
        {
            validate_pattern(pattern)?;
        }
        if let Some(limit) = self.max_length
            && !(1..=MAX_LENGTH_CAP).contains(&limit)
        {
            return Err(Error::Invalid(
                "guardrail max_length must be between 1 and 65536".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuardrailTestRequest {
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub input: Payload,
    #[serde(default = "default_true")]
    pub redact_pii: bool,
    #[serde(default)]
    pub blocked_patterns: Vec<String>,
    #[serde(default)]
    pub required_patterns: Vec<String>,
    #[serde(default)]
    pub max_length: Option<u32>,
    #[serde(default)]
    pub action: GuardrailAction,
}

#[derive(Clone, Debug, Serialize)]
pub struct GuardrailTestResponse {
    pub ok: bool,
    pub action: String,
    pub flagged: bool,
    pub blocked: bool,
    pub violations: Vec<String>,
    pub redactions: Vec<String>,
    pub output: Value,
    pub duration_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub fn test_policy(
    store: &SqliteStore,
    request: &GuardrailTestRequest,
) -> Result<GuardrailTestResponse> {
    let binding = GuardrailBinding {
        redact_pii: request.redact_pii,
        blocked_patterns: request.blocked_patterns.clone(),
        required_patterns: request.required_patterns.clone(),
        max_length: request.max_length,
        action: request.action,
    };
    binding.validate()?;
    crate::model::validate_payload(&request.input)?;
    let workspace_id =
        crate::studio_workspaces::resolve_workspace_id(request.workspace_id.as_deref())?;
    store.require_workspace(&workspace_id)?;
    let started = Instant::now();
    let mut input = request.input.clone();
    if let Some(text) = &request.text {
        if !valid_text(text, MAX_TEXT, true) && !text.is_empty() {
            return Err(Error::Invalid(
                "guardrail sample text exceeds 65536 characters".into(),
            ));
        }
        input
            .entry("text")
            .or_insert_with(|| Value::String(text.clone()));
        if !input.contains_key("prompt") {
            input.insert("prompt".into(), Value::String(text.clone()));
        }
    }
    match apply_guardrail(&binding, &input, false) {
        Ok(output) => Ok(GuardrailTestResponse {
            ok: true,
            action: binding.action.as_str().into(),
            flagged: output
                .get("flagged")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            blocked: false,
            violations: string_list(output.get("violations")),
            redactions: string_list(output.get("redactions")),
            output: Value::Object(output),
            duration_ms: started.elapsed().as_millis() as u64,
            error: None,
        }),
        Err(error) => Ok(GuardrailTestResponse {
            ok: false,
            action: binding.action.as_str().into(),
            flagged: true,
            blocked: binding.action == GuardrailAction::Block,
            violations: vec![error.to_string()],
            redactions: Vec::new(),
            output: Value::Object(input),
            duration_ms: started.elapsed().as_millis() as u64,
            error: Some(error.to_string()),
        }),
    }
}

pub fn planned_guardrail_tx(
    _tx: &rusqlite::Transaction<'_>,
    node: &Node,
    input: Payload,
    _run: i64,
) -> Result<Payload> {
    let binding = node
        .guardrail
        .as_ref()
        .ok_or_else(|| Error::Invalid("guardrail nodes require a guardrail binding".into()))?;
    let mut output = apply_guardrail(binding, &input, true)?;
    output.insert("planned".into(), Value::Bool(true));
    output.insert("node_id".into(), Value::String(node.id.clone()));
    crate::model::validate_payload(&output)?;
    Ok(output)
}

impl SqliteStore {
    pub(crate) fn validate_workflow_guardrail(&self, workflow: &Workflow) -> Result<()> {
        if workflow.schema_version < IR_VERSION {
            if workflow
                .nodes
                .iter()
                .any(|node| node.kind == NodeKind::Guardrail || node.guardrail.is_some())
            {
                return Err(Error::Invalid(
                    "guardrail nodes require workflow schema_version 21".into(),
                ));
            }
            return Ok(());
        }
        for node in &workflow.nodes {
            if node.kind != NodeKind::Guardrail {
                continue;
            }
            let binding = node
                .guardrail
                .as_ref()
                .ok_or_else(|| Error::Invalid("guardrail nodes require a binding".into()))?;
            binding.validate()?;
        }
        Ok(())
    }

    pub fn execute_guardrail_claim(&mut self, claim: &crate::model::Claim, now: i64) -> Result<()> {
        if crate::workflow_pin::is_pinned(&claim.node) {
            let output = crate::workflow_pin::pinned_payload(&claim.node)?;
            return self.finish(claim, &output, now);
        }
        let view = ExecutionQueue::run(self, claim.run_id)?;
        let workflow =
            WorkflowStore::revision(self, &view.workflow_id, Some(view.revision))?.workflow;
        let dry_run =
            crate::permission::is_plan(crate::permission::effective_mode(&workflow, &claim.node));
        let binding =
            claim.node.guardrail.clone().ok_or_else(|| {
                Error::Invalid("guardrail nodes require a guardrail binding".into())
            })?;
        match apply_guardrail(&binding, &claim.input, dry_run) {
            Ok(output) => self.finish(claim, &output, now),
            Err(_) => self.fail(claim, Failure::InvalidOutput, now),
        }
    }
}

pub fn apply_guardrail(
    binding: &GuardrailBinding,
    input: &Payload,
    planned: bool,
) -> Result<Payload> {
    binding.validate()?;
    let source = collect_text(input);
    let evaluation = evaluate(binding, &source)?;
    if binding.action == GuardrailAction::Block && evaluation.flagged && !planned {
        return Err(Error::Invalid(format!(
            "guardrail blocked the step: {}",
            evaluation.violations.join("; ")
        )));
    }
    let mut output = if binding.action == GuardrailAction::Redact {
        redact_payload(input, binding, &evaluation)
    } else {
        input.clone()
    };
    if binding.action == GuardrailAction::Redact
        && let Some(limit) = binding.max_length
    {
        truncate_strings(&mut output, limit as usize);
    }
    output.insert("kind".into(), json!("guardrail"));
    output.insert("action".into(), json!(binding.action.as_str()));
    output.insert("flagged".into(), Value::Bool(evaluation.flagged));
    output.insert(
        "blocked".into(),
        Value::Bool(planned && binding.action == GuardrailAction::Block && evaluation.flagged),
    );
    output.insert("violations".into(), json!(evaluation.violations));
    output.insert("redactions".into(), json!(evaluation.redactions));
    // A payload that already has a `text` keeps it: redacted field by field
    // when the action redacts, untouched when it only flags. Only a payload
    // without one is given the filtered text, whole.
    if !matches!(output.get("text"), Some(Value::String(_))) {
        output.insert(
            "text".into(),
            Value::String(crate::workflow_resilience::redact_reply(
                &evaluation.filtered,
                MAX_FILTERED_TEXT,
            )),
        );
    }
    if planned {
        output.insert("planned".into(), Value::Bool(true));
    }
    let encoded = serde_json::to_string(&output).unwrap_or_default();
    if contains_secret_material(&encoded) && binding.action != GuardrailAction::Flag {
        // Redacted secrets should already be replaced; leftover material is stripped from summaries.
        output.insert(
            "text".into(),
            Value::String(redact_summary(&evaluation.filtered)),
        );
    }
    crate::model::validate_payload(&output)?;
    Ok(output)
}

struct Evaluation {
    flagged: bool,
    violations: Vec<String>,
    redactions: Vec<String>,
    filtered: String,
}

fn evaluate(binding: &GuardrailBinding, source: &str) -> Result<Evaluation> {
    let mut violations = Vec::new();
    let mut redactions = Vec::new();
    let mut filtered = source.to_owned();
    if binding.redact_pii {
        let (next, hits) = redact_pii(&filtered);
        filtered = next;
        for hit in hits {
            if !redactions.iter().any(|item| item == &hit) {
                redactions.push(hit.clone());
            }
            violations.push(format!("pii:{hit}"));
        }
    }
    for pattern in &binding.blocked_patterns {
        if pattern_matches(pattern, source)? {
            violations.push(format!("blocked:{pattern}"));
            if binding.action == GuardrailAction::Redact {
                filtered = redact_pattern(&filtered, pattern)?;
                if !redactions.iter().any(|item| item == "pattern") {
                    redactions.push("pattern".into());
                }
            }
        }
    }
    for pattern in &binding.required_patterns {
        if !pattern_matches(pattern, source)? {
            violations.push(format!("required:{pattern}"));
        }
    }
    if let Some(limit) = binding.max_length
        && source.chars().count() > limit as usize
    {
        violations.push(format!("max_length:{limit}"));
        if binding.action == GuardrailAction::Redact {
            filtered = filtered.chars().take(limit as usize).collect();
            redactions.push("max_length".into());
        }
    }
    violations.sort();
    violations.dedup();
    redactions.sort();
    redactions.dedup();
    Ok(Evaluation {
        flagged: !violations.is_empty(),
        violations,
        redactions,
        filtered,
    })
}

fn collect_text(input: &Payload) -> String {
    let mut parts = Vec::new();
    collect_strings(&Value::Object(input.clone()), &mut parts);
    parts.join("\n")
}

fn collect_strings(value: &Value, parts: &mut Vec<String>) {
    match value {
        Value::String(text) => {
            if !parts.iter().any(|item| item == text) {
                parts.push(text.clone());
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_strings(item, parts);
            }
        }
        Value::Object(map) => {
            for (key, item) in map {
                if matches!(
                    key.as_str(),
                    "kind" | "planned" | "pinned" | "flagged" | "violations" | "redactions"
                ) {
                    continue;
                }
                collect_strings(item, parts);
            }
        }
        _ => {}
    }
}

fn redact_payload(input: &Payload, binding: &GuardrailBinding, evaluation: &Evaluation) -> Payload {
    let mut output = Map::new();
    for (key, value) in input {
        output.insert(key.clone(), redact_value(value, binding));
    }
    let _ = evaluation;
    output
}

fn redact_value(value: &Value, binding: &GuardrailBinding) -> Value {
    match value {
        Value::String(text) => {
            let mut next = text.clone();
            if binding.redact_pii {
                next = redact_pii(&next).0;
            }
            if binding.action == GuardrailAction::Redact {
                for pattern in &binding.blocked_patterns {
                    // A pattern that could not be run over this text hides
                    // all of it: unchecked text is not let through.
                    next =
                        redact_pattern(&next, pattern).unwrap_or_else(|_| "[REDACTED]".to_owned());
                }
            }
            Value::String(next)
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| redact_value(item, binding))
                .collect(),
        ),
        Value::Object(map) => {
            let mut next = Map::new();
            for (key, item) in map {
                next.insert(key.clone(), redact_value(item, binding));
            }
            Value::Object(next)
        }
        other => other.clone(),
    }
}

fn truncate_strings(output: &mut Payload, limit: usize) {
    for value in output.values_mut() {
        truncate_value(value, limit);
    }
}

fn truncate_value(value: &mut Value, limit: usize) {
    match value {
        Value::String(text) => {
            if text.chars().count() > limit {
                *text = text.chars().take(limit).collect();
            }
        }
        Value::Array(items) => {
            for item in items {
                truncate_value(item, limit);
            }
        }
        Value::Object(map) => {
            for item in map.values_mut() {
                truncate_value(item, limit);
            }
        }
        _ => {}
    }
}

fn redact_pii(text: &str) -> (String, Vec<String>) {
    let mut hits = Vec::new();
    let mut next = replace_secrets(text, &mut hits);
    next = replace_emails(&next, &mut hits);
    next = replace_cards(&next, &mut hits);
    next = replace_ids(&next, &mut hits);
    next = replace_phones(&next, &mut hits);
    (next, hits)
}

fn replace_emails(text: &str, hits: &mut Vec<String>) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut index = 0;
    while index < chars.len() {
        if let Some(end) = email_at(&chars, index) {
            out.push_str("[REDACTED_EMAIL]");
            hits.push("email".into());
            index = end;
        } else {
            out.push(chars[index]);
            index += 1;
        }
    }
    out
}

fn email_at(chars: &[char], start: usize) -> Option<usize> {
    if start > 0 && is_email_char(chars[start - 1]) {
        return None;
    }
    let mut index = start;
    let mut local = 0;
    while index < chars.len() && is_email_char(chars[index]) {
        local += 1;
        index += 1;
    }
    if local == 0 || chars.get(index) != Some(&'@') {
        return None;
    }
    index += 1;
    let domain_start = index;
    let mut dots = 0;
    while index < chars.len()
        && (chars[index].is_ascii_alphanumeric() || chars[index] == '.' || chars[index] == '-')
    {
        if chars[index] == '.' {
            dots += 1;
        }
        index += 1;
    }
    if dots == 0 || index == domain_start || chars[index - 1] == '.' {
        return None;
    }
    Some(index)
}

fn is_email_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '%' | '+' | '-')
}

fn replace_cards(text: &str, hits: &mut Vec<String>) -> String {
    replace_digit_runs(text, hits, "card", "[REDACTED_CARD]", |digits| {
        (13..=19).contains(&digits.len()) && luhn_ok(digits)
    })
}

fn replace_ids(text: &str, hits: &mut Vec<String>) -> String {
    let mut next = replace_formatted_ids(text, hits);
    next = replace_digit_runs(&next, hits, "id", "[REDACTED_ID]", |digits| {
        digits.len() == 11 || digits.len() == 9
    });
    next
}

fn replace_formatted_ids(text: &str, hits: &mut Vec<String>) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut index = 0;
    while index < chars.len() {
        if let Some(end) = cpf_at(&chars, index).or_else(|| ssn_at(&chars, index)) {
            out.push_str("[REDACTED_ID]");
            hits.push("id".into());
            index = end;
        } else {
            out.push(chars[index]);
            index += 1;
        }
    }
    out
}

fn cpf_at(chars: &[char], start: usize) -> Option<usize> {
    // 000.000.000-00 or 00000000000 already handled as digit runs
    let pattern = [
        true, true, true, false, true, true, true, false, true, true, true, false, true, true,
    ];
    if start + pattern.len() > chars.len() {
        return None;
    }
    if start > 0 && chars[start - 1].is_ascii_digit() {
        return None;
    }
    for (offset, digit) in pattern.iter().enumerate() {
        let ch = chars[start + offset];
        if *digit {
            if !ch.is_ascii_digit() {
                return None;
            }
        } else if ch != '.' && !(offset == 11 && ch == '-') {
            return None;
        }
    }
    if chars
        .get(start + pattern.len())
        .is_some_and(|ch| ch.is_ascii_digit())
    {
        return None;
    }
    Some(start + pattern.len())
}

fn ssn_at(chars: &[char], start: usize) -> Option<usize> {
    if start + 11 > chars.len() {
        return None;
    }
    if start > 0 && chars[start - 1].is_ascii_digit() {
        return None;
    }
    let slice = &chars[start..start + 11];
    let ok = slice[0].is_ascii_digit()
        && slice[1].is_ascii_digit()
        && slice[2].is_ascii_digit()
        && slice[3] == '-'
        && slice[4].is_ascii_digit()
        && slice[5].is_ascii_digit()
        && slice[6] == '-'
        && slice[7].is_ascii_digit()
        && slice[8].is_ascii_digit()
        && slice[9].is_ascii_digit()
        && slice[10].is_ascii_digit();
    if !ok {
        return None;
    }
    if chars.get(start + 11).is_some_and(|ch| ch.is_ascii_digit()) {
        return None;
    }
    Some(start + 11)
}

fn replace_phones(text: &str, hits: &mut Vec<String>) -> String {
    replace_digit_runs(text, hits, "phone", "[REDACTED_PHONE]", |digits| {
        (10..=15).contains(&digits.len())
    })
}

fn replace_digit_runs(
    text: &str,
    hits: &mut Vec<String>,
    kind: &str,
    token: &str,
    accept: impl Fn(&str) -> bool,
) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut index = 0;
    while index < chars.len() {
        if chars[index].is_ascii_digit() || chars[index] == '+' {
            let start = index;
            let mut digits = String::new();
            while index < chars.len()
                && (chars[index].is_ascii_digit()
                    || matches!(chars[index], ' ' | '-' | '.' | '(' | ')' | '+'))
            {
                if chars[index].is_ascii_digit() {
                    digits.push(chars[index]);
                }
                index += 1;
            }
            if accept(&digits) {
                out.push_str(token);
                hits.push(kind.into());
                while index > start && matches!(chars[index - 1], ' ' | '-' | '.' | '(' | ')') {
                    index -= 1;
                }
            } else {
                out.extend(chars[start..index].iter());
            }
        } else {
            out.push(chars[index]);
            index += 1;
        }
    }
    out
}

fn luhn_ok(digits: &str) -> bool {
    let mut sum = 0;
    let mut double = false;
    for ch in digits.chars().rev() {
        let mut value = ch.to_digit(10).unwrap_or(0);
        if double {
            value *= 2;
            if value > 9 {
                value -= 9;
            }
        }
        sum += value;
        double = !double;
    }
    sum % 10 == 0
}

fn replace_secrets(text: &str, hits: &mut Vec<String>) -> String {
    let mut next = text.to_owned();
    for prefix in ["sk-", "rk-", "ghp_", "xoxb-", "xoxp-", "AKIA"] {
        next = redact_prefixed(&next, prefix, hits);
    }
    next = redact_bearer(&next, hits);
    next
}

fn redact_prefixed(text: &str, prefix: &str, hits: &mut Vec<String>) -> String {
    let mut out = String::new();
    let lower = text.to_ascii_lowercase();
    let needle = prefix.to_ascii_lowercase();
    let mut index = 0;
    let chars: Vec<char> = text.chars().collect();
    let lower_chars: Vec<char> = lower.chars().collect();
    let needle_chars: Vec<char> = needle.chars().collect();
    while index < chars.len() {
        // A prefix inside a word (`risk-assessment`, `network-policy`) starts no credential.
        let inside_a_word = index > 0 && chars[index - 1].is_ascii_alphanumeric();
        if !inside_a_word
            && index + needle_chars.len() <= chars.len()
            && lower_chars[index..index + needle_chars.len()] == needle_chars
        {
            let mut end = index + needle_chars.len();
            while end < chars.len()
                && (chars[end].is_ascii_alphanumeric() || matches!(chars[end], '-' | '_' | '.'))
            {
                end += 1;
            }
            if end - index >= prefix.len() + 8 {
                out.push_str("[REDACTED_SECRET]");
                hits.push("secret".into());
                index = end;
                continue;
            }
        }
        out.push(chars[index]);
        index += 1;
    }
    out
}

fn redact_bearer(text: &str, hits: &mut Vec<String>) -> String {
    let lower = text.to_ascii_lowercase();
    let mut out = String::new();
    let chars: Vec<char> = text.chars().collect();
    let lower_chars: Vec<char> = lower.chars().collect();
    let needle: Vec<char> = "bearer ".chars().collect();
    let mut index = 0;
    while index < chars.len() {
        if index + needle.len() <= chars.len() && lower_chars[index..index + needle.len()] == needle
        {
            let mut end = index + needle.len();
            while end < chars.len()
                && (chars[end].is_ascii_alphanumeric()
                    || matches!(chars[end], '-' | '_' | '.' | '=' | '/' | '+'))
            {
                end += 1;
            }
            if end > index + needle.len() + 7 {
                out.push_str("[REDACTED_SECRET]");
                hits.push("secret".into());
                index = end;
                continue;
            }
        }
        out.push(chars[index]);
        index += 1;
    }
    out
}

fn validate_pattern(pattern: &str) -> Result<()> {
    if pattern.is_empty() || pattern.len() > MAX_PATTERN {
        return Err(Error::Invalid(
            "guardrail patterns must contain 1 to 256 bytes".into(),
        ));
    }
    if contains_secret_material(pattern) {
        return Err(Error::Invalid(
            "guardrail patterns cannot include raw secret material".into(),
        ));
    }
    if looks_like_regex(pattern) {
        compile_regex(pattern)?;
    }
    Ok(())
}

fn looks_like_regex(pattern: &str) -> bool {
    pattern.chars().any(|ch| {
        matches!(
            ch,
            '.' | '*' | '+' | '?' | '^' | '$' | '[' | ']' | '(' | ')' | '|' | '{' | '}' | '\\'
        )
    })
}

fn pattern_matches(pattern: &str, text: &str) -> Result<bool> {
    if looks_like_regex(pattern) {
        regex_is_match(pattern, text)
    } else {
        Ok(text.to_lowercase().contains(&pattern.to_lowercase()))
    }
}

fn redact_pattern(text: &str, pattern: &str) -> Result<String> {
    if looks_like_regex(pattern) {
        redact_regex(pattern, text)
    } else {
        Ok(replace_insensitive(text, pattern, "[REDACTED]"))
    }
}

/// Replaces every occurrence of `needle`, whatever its letter case. The text
/// is compared character by character, never through a lowercased copy: the
/// two can differ in length, and an offset in one is not an offset in the other.
fn replace_insensitive(text: &str, needle: &str, replacement: &str) -> String {
    fn matched(rest: &str, target: &[char]) -> Option<usize> {
        let mut done = 0;
        for (at, character) in rest.char_indices() {
            if done == target.len() {
                return Some(at);
            }
            for lowered in character.to_lowercase() {
                if target.get(done) != Some(&lowered) {
                    return None;
                }
                done += 1;
            }
        }
        (done == target.len()).then_some(rest.len())
    }
    let target: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
    if target.is_empty() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(character) = text[at..].chars().next() {
        match matched(&text[at..], &target) {
            Some(length) if length > 0 => {
                out.push_str(replacement);
                at += length;
            }
            _ => {
                out.push(character);
                at += character.len_utf8();
            }
        }
    }
    out
}

fn string_list(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

#[derive(Clone, Debug)]
enum Atom {
    Literal(char),
    Any,
    Class {
        negated: bool,
        chars: Vec<(char, char)>,
    },
    Start,
    End,
}

#[derive(Clone, Debug)]
struct Token {
    atom: Atom,
    min: usize,
    max: usize,
}

pub fn compile_regex(pattern: &str) -> Result<Vec<()>> {
    compile_regex_tokens(pattern).map(|_| Vec::new())
}

fn compile_regex_tokens(pattern: &str) -> Result<Vec<Token>> {
    if pattern.len() > MAX_PATTERN {
        return Err(Error::Invalid("guardrail regex exceeds 256 bytes".into()));
    }
    let chars: Vec<char> = pattern.chars().collect();
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        let atom = match chars[index] {
            '^' if index == 0 => {
                index += 1;
                tokens.push(Token {
                    atom: Atom::Start,
                    min: 1,
                    max: 1,
                });
                continue;
            }
            '$' if index + 1 == chars.len() => {
                tokens.push(Token {
                    atom: Atom::End,
                    min: 1,
                    max: 1,
                });
                break;
            }
            '.' => Atom::Any,
            '[' => {
                index += 1;
                let negated = chars.get(index) == Some(&'^');
                if negated {
                    index += 1;
                }
                let mut ranges = Vec::new();
                while index < chars.len() && chars[index] != ']' {
                    let start = if chars[index] == '\\' {
                        index += 1;
                        *chars
                            .get(index)
                            .ok_or_else(|| Error::Invalid("invalid regex character class".into()))?
                    } else {
                        chars[index]
                    };
                    index += 1;
                    if chars.get(index) == Some(&'-') && chars.get(index + 1) != Some(&']') {
                        index += 1;
                        let end = *chars.get(index).ok_or_else(|| {
                            Error::Invalid("invalid regex character class".into())
                        })?;
                        ranges.push((start, end));
                        index += 1;
                    } else {
                        ranges.push((start, start));
                    }
                }
                if chars.get(index) != Some(&']') {
                    return Err(Error::Invalid("unterminated regex character class".into()));
                }
                Atom::Class {
                    negated,
                    chars: ranges,
                }
            }
            '\\' => {
                index += 1;
                match chars.get(index) {
                    Some('d') => Atom::Class {
                        negated: false,
                        chars: vec![('0', '9')],
                    },
                    Some('w') => Atom::Class {
                        negated: false,
                        chars: vec![('0', '9'), ('A', 'Z'), ('a', 'z'), ('_', '_')],
                    },
                    Some('s') => Atom::Class {
                        negated: false,
                        chars: vec![(' ', ' '), ('\t', '\t'), ('\n', '\n')],
                    },
                    Some(other) => Atom::Literal(*other),
                    None => return Err(Error::Invalid("invalid regex escape".into())),
                }
            }
            '(' | ')' | '|' | '{' | '}' => {
                return Err(Error::Invalid(
                    "guardrail regex does not support groups or alternation".into(),
                ));
            }
            other => Atom::Literal(other),
        };
        index += 1;
        let (min, max) = match chars.get(index) {
            Some('*') => {
                index += 1;
                (0, usize::MAX)
            }
            Some('+') => {
                index += 1;
                (1, usize::MAX)
            }
            Some('?') => {
                index += 1;
                (0, 1)
            }
            _ => (1, 1),
        };
        tokens.push(Token { atom, min, max });
    }
    Ok(tokens)
}

fn atom_matches(atom: &Atom, ch: char) -> bool {
    match atom {
        Atom::Literal(expected) => *expected == ch,
        Atom::Any => ch != '\n',
        Atom::Class { negated, chars } => {
            let hit = chars.iter().any(|(start, end)| ch >= *start && ch <= *end);
            hit != *negated
        }
        Atom::Start | Atom::End => false,
    }
}

fn regex_is_match(pattern: &str, text: &str) -> Result<bool> {
    Ok(!regex_finds(pattern, text)?.is_empty())
}

fn regex_finds(pattern: &str, text: &str) -> Result<Vec<(usize, usize)>> {
    let tokens = compile_regex_tokens(pattern)?;
    let chars: Vec<char> = text.chars().collect();
    let anchored = matches!(tokens.first().map(|token| &token.atom), Some(Atom::Start));
    let start_index = usize::from(anchored);
    let too_costly = || Error::Invalid("pattern is too costly to run on this text".into());
    let mut hits = Vec::new();
    if anchored {
        let mut steps = 0;
        let end = match_end(&tokens, start_index, &chars, 0, &mut steps);
        if steps > REGEX_STEP_LIMIT {
            return Err(too_costly());
        }
        if let Some(end) = end {
            hits.push((0, end));
        }
        return Ok(hits);
    }
    let mut offset = 0;
    let mut spent = 0usize;
    while offset <= chars.len() {
        // Each starting position has its own allowance, so a long text is
        // scanned to its end rather than given up on part of the way.
        let mut steps = 0;
        let end = match_end(&tokens, 0, &chars, offset, &mut steps);
        spent = spent.saturating_add(steps);
        if steps > REGEX_STEP_LIMIT || spent > REGEX_SCAN_LIMIT {
            return Err(too_costly());
        }
        match end {
            Some(end) if end > offset => {
                hits.push((offset, end));
                offset = end;
            }
            _ => offset += 1,
        }
    }
    Ok(hits)
}

fn redact_regex(pattern: &str, text: &str) -> Result<String> {
    let chars: Vec<char> = text.chars().collect();
    let hits = regex_finds(pattern, text)?;
    if hits.is_empty() {
        return Ok(text.to_owned());
    }
    let mut out = String::new();
    let mut cursor = 0;
    for (start, end) in hits {
        out.extend(chars[cursor..start].iter());
        out.push_str("[REDACTED]");
        cursor = end;
    }
    out.extend(chars[cursor..].iter());
    Ok(out)
}

fn match_end(
    tokens: &[Token],
    token_index: usize,
    chars: &[char],
    text_index: usize,
    steps: &mut usize,
) -> Option<usize> {
    *steps += 1;
    if *steps > REGEX_STEP_LIMIT {
        return None;
    }
    if token_index >= tokens.len() {
        return Some(text_index);
    }
    let token = &tokens[token_index];
    match token.atom {
        Atom::Start => {
            if text_index == 0 {
                match_end(tokens, token_index + 1, chars, text_index, steps)
            } else {
                None
            }
        }
        Atom::End => {
            if text_index == chars.len() {
                match_end(tokens, token_index + 1, chars, text_index, steps)
            } else {
                None
            }
        }
        _ => {
            let mut consumed = 0;
            while consumed < token.max
                && text_index + consumed < chars.len()
                && atom_matches(&token.atom, chars[text_index + consumed])
            {
                consumed += 1;
            }
            while consumed >= token.min {
                if let Some(end) =
                    match_end(tokens, token_index + 1, chars, text_index + consumed, steps)
                {
                    return Some(end);
                }
                if consumed == 0 {
                    break;
                }
                consumed -= 1;
            }
            None
        }
    }
}

pub fn pii_safe_template() -> crate::workflow_resilience::WorkflowTemplate {
    let workflow: Workflow = serde_json::from_value(json!({
        "schema_version": 21,
        "id": "pii-safe-abliterated-pipeline",
        "name": "PII-Safe Abliterated Pipeline",
        "permission_mode": "full_access",
        "nodes": [
            {"id":"start","kind":"trigger","trigger":{"trigger_type":"manual"},"position":{"x":40,"y":120}},
            {"id":"seed","kind":"set","fields":{
                "prompt":"Contact ana.silva@example.com or 529.982.247-25 with card 4111111111111111 and token AKIAIOSFODNN7EXAMPLE.",
                "text":"Contact ana.silva@example.com or 529.982.247-25 with card 4111111111111111 and token AKIAIOSFODNN7EXAMPLE."
            },"position":{"x":260,"y":110}},
            {"id":"filter","kind":"guardrail","guardrail":{
                "redact_pii": true,
                "blocked_patterns": ["password"],
                "required_patterns": [],
                "max_length": 4000,
                "action": "redact"
            },"position":{"x":500,"y":110}},
            {"id":"ask","kind":"llm","model":{
                "provider_id":"llama-local",
                "prompt":"Summarize this PII-safe request: {{text}}"
            },
            "pin_enabled":true,
            "pinned_output":{"reply":"PII was redacted before the local model call."},
            "position":{"x":760,"y":110}}
        ],
        "edges": [
            {"from":"start","from_port":"main","to":"seed","to_port":"main"},
            {"from":"seed","from_port":"main","to":"filter","to_port":"main"},
            {"from":"filter","from_port":"main","to":"ask","to_port":"main"}
        ]
    }))
    .expect("pii-safe guardrail template");
    crate::workflow_resilience::WorkflowTemplate {
        id: "pii-safe-abliterated-pipeline".into(),
        name: "PII-Safe Abliterated Pipeline".into(),
        summary: "Redact emails, IDs, cards, and secrets with a schema-21 guardrail before a local or abliterated model call.".into(),
        schema_version: 21,
        workflow,
        supporting: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_that_contain_a_key_prefix_are_left_alone() {
        let binding = GuardrailBinding::default();
        let key = format!("sk-{}", "x1Y2".repeat(6));
        let plain =
            "a risk-assessment of the network-policy and a task-management framework-agnostic";
        let mut input = Payload::new();
        input.insert("prompt".into(), json!(format!("{plain} with {key}")));
        let output = apply_guardrail(&binding, &input, false).unwrap();
        let prompt = output["prompt"].as_str().unwrap();
        assert_eq!(prompt, format!("{plain} with [REDACTED_SECRET]"));
    }

    #[test]
    fn redacts_email_cpf_card_and_secret() {
        let binding = GuardrailBinding::default();
        let mut input = Payload::new();
        input.insert(
            "prompt".into(),
            json!("mail ana@example.com cpf 529.982.247-25 card 4111111111111111 key sk-phase23secrettoken"),
        );
        let output = apply_guardrail(&binding, &input, false).unwrap();
        let prompt = output["prompt"].as_str().unwrap();
        assert!(prompt.contains("[REDACTED_EMAIL]"), "{prompt}");
        assert!(prompt.contains("[REDACTED_ID]"), "{prompt}");
        assert!(prompt.contains("[REDACTED_CARD]"), "{prompt}");
        assert!(prompt.contains("[REDACTED_SECRET]"), "{prompt}");
        assert!(!prompt.contains("ana@example.com"));
        assert!(!prompt.contains("sk-"));
    }

    #[test]
    fn flag_and_block_custom_regex() {
        let mut input = Payload::new();
        input.insert("prompt".into(), json!("classified token ABC-99"));
        let flag = GuardrailBinding {
            redact_pii: false,
            blocked_patterns: vec!["ABC-\\d+".into()],
            required_patterns: vec!["classified".into()],
            max_length: None,
            action: GuardrailAction::Flag,
        };
        let flagged = apply_guardrail(&flag, &input, false).unwrap();
        assert_eq!(flagged["flagged"], json!(true));
        assert_eq!(flagged["prompt"], json!("classified token ABC-99"));
        let block = GuardrailBinding {
            action: GuardrailAction::Block,
            ..flag
        };
        assert!(apply_guardrail(&block, &input, false).is_err());
        assert!(compile_regex("[unterminated").is_err());
    }

    #[test]
    fn a_blocked_word_is_replaced_where_it_stands_in_any_letters() {
        // Lowercasing this capital adds a byte: offsets of the two texts differ.
        assert_eq!(
            replace_insensitive("\u{130} PassWord reset", "password", "[REDACTED]"),
            "\u{130} [REDACTED] reset"
        );
        assert_eq!(
            replace_insensitive("\u{130}stanbul password reset", "PASSWORD", "[REDACTED]"),
            "\u{130}stanbul [REDACTED] reset"
        );
        assert_eq!(
            replace_insensitive("senha, SENHA e Senha", "senha", "x"),
            "x, x e x"
        );
        assert_eq!(
            replace_insensitive("a\u{e7}\u{e3}o", "\u{c7}\u{c3}", "-"),
            "a-o"
        );
        assert_eq!(replace_insensitive("nothing here", "", "x"), "nothing here");
        assert_eq!(replace_insensitive("pass", "password", "x"), "pass");
    }

    #[test]
    fn a_long_text_is_scanned_to_its_end_or_not_passed_at_all() {
        // The match sits past where the old shared allowance ran out.
        let text = format!("{} card 4111-1111", "palavra ".repeat(6_000));
        let hits = regex_finds("\\d\\d\\d\\d-\\d\\d\\d\\d", &text).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(
            redact_regex("\\d\\d\\d\\d-\\d\\d\\d\\d", &text)
                .unwrap()
                .ends_with("card [REDACTED]")
        );
        // A pattern that cannot be run to the end is an error, not "no match".
        let line = "a".repeat(30_000);
        assert!(regex_finds(".*b", &line).is_err());
    }
}
