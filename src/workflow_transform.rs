//! Schema-14 deterministic JSON transform nodes; schema-27 adds list operations
//! (sort, limit, dedupe, summarize, split out) on an array inside the payload;
//! schema-28 adds dates, hashes, encodings and operations on two lists;
//! schema-29 adds stopping a run with an error and answering a webhook.
use crate::datetime::{DatePart, DateUnit, Moment, Rounding};
use crate::model::{Error, Node, NodeKind, Payload, Result, valid_id, valid_text};
use crate::model_providers::contains_secret_material;
use crate::ports::ExecutionQueue;
use crate::schedule_zone::Zone;
use crate::sqlite::SqliteStore;
use crate::transform_codec::{Codec, DigestEncoding, HashAlgorithm};
use crate::webhook_response::{RESPONSE_KEY, ResponseType};
use crate::workspace_vars::{interpolate, interpolate_value};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};

mod sql;

/// Removes what the expression scope added to a step's input, so that a
/// step's output holds its own data and not every earlier node's.
///
/// The scope adds each node's last output under the node's id. A key is the
/// scope's only while it still holds that value: when the transform wrote its
/// own result under a name that happens to be a node id (an `output_field`
/// named after the node, say), the result stays.
pub(crate) fn strip_expression_scope(output: &mut Payload, original: &Payload, scoped: &Payload) {
    output.remove("$node");
    if !original.contains_key("trigger") && output.get("trigger") == scoped.get("trigger") {
        output.remove("trigger");
    }
    if let Some(Value::Object(nodes)) = scoped.get("$node") {
        for key in nodes.keys() {
            if !original.contains_key(key) && output.get(key) == scoped.get(key) {
                output.remove(key);
            }
        }
    }
}

pub const IR_VERSION: u32 = 14;
/// The schema that introduced the list operations.
pub const LIST_VERSION: u32 = 27;
/// Dates, hashes, encodings and operations on two lists.
pub const VALUE_VERSION: u32 = 28;
/// Stopping a run with an error and answering a webhook.
pub const FLOW_VERSION: u32 = 29;
/// The output key that holds the message of a `stop_error` step.
pub const STOP_KEY: &str = "stop_error";
const MAX_STOP_MESSAGE: usize = 500;
const MAX_FORMAT: usize = 64;
const MAX_MATCH_KEYS: usize = 8;
const MAX_KEYS: usize = 64;
const MAX_AGGREGATIONS: usize = 16;
const MAX_LIMIT: u32 = 10_000;
const MAX_TEMPLATE: usize = 8_192;

/// What a `respond` step sent as a file is told when it also carries a body.
pub const RESPOND_FILE_ALONE: &str =
    "respond sent as a file takes file_id and no body: clear template and value_path";
/// What it is told when it names no file.
pub const RESPOND_FILE_ID: &str = "respond sent as a file needs file_id: the id of a file in the File Vault, written as it is. A placeholder is not taken: the saved workflow names the file its callers may have";
/// What any other step is told of the two file fields.
pub const FILE_FIELDS_ELSEWHERE: &str =
    "file_id and file_inline belong to a respond step sent as a file (content_type: file)";
/// Why a `respond` step fails when its file is not there.
pub const RESPOND_FILE_MISSING: &str =
    "respond with a file: no file with that id is in this workspace's File Vault";
const MAX_PATH: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransformOp {
    Pick,
    Rename,
    Template,
    FilterArray,
    Merge,
    Sort,
    Limit,
    Dedupe,
    Summarize,
    SplitOut,
    DateNow,
    DateFormat,
    DateAdd,
    DateDiff,
    DateExtract,
    DateRound,
    Hash,
    Encode,
    Uuid,
    MergeLists,
    MergeSql,
    CompareLists,
    StopError,
    Respond,
}

impl TransformOp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pick => "pick",
            Self::Rename => "rename",
            Self::Template => "template",
            Self::FilterArray => "filter_array",
            Self::Merge => "merge",
            Self::Sort => "sort",
            Self::Limit => "limit",
            Self::Dedupe => "dedupe",
            Self::Summarize => "summarize",
            Self::SplitOut => "split_out",
            Self::DateNow => "date_now",
            Self::DateFormat => "date_format",
            Self::DateAdd => "date_add",
            Self::DateDiff => "date_diff",
            Self::DateExtract => "date_extract",
            Self::DateRound => "date_round",
            Self::Hash => "hash",
            Self::Encode => "encode",
            Self::Uuid => "uuid",
            Self::MergeLists => "merge_lists",
            Self::MergeSql => "merge_sql",
            Self::CompareLists => "compare_lists",
            Self::StopError => "stop_error",
            Self::Respond => "respond",
        }
    }

    /// Whether the operation reads the list at `array_path`.
    pub fn reads_list(self) -> bool {
        matches!(
            self,
            Self::Sort
                | Self::Limit
                | Self::Dedupe
                | Self::Summarize
                | Self::SplitOut
                | Self::MergeLists
                | Self::MergeSql
                | Self::CompareLists
        )
    }

    /// Whether the operation reads one value at `value_path`.
    fn reads_value(self) -> bool {
        matches!(
            self,
            Self::DateFormat
                | Self::DateAdd
                | Self::DateDiff
                | Self::DateExtract
                | Self::DateRound
                | Self::Hash
                | Self::Encode
        )
    }

    /// The oldest workflow schema a document using this operation may declare.
    pub fn min_schema(self) -> u32 {
        match self {
            Self::Pick | Self::Rename | Self::Template | Self::FilterArray | Self::Merge => {
                IR_VERSION
            }
            Self::Sort | Self::Limit | Self::Dedupe | Self::Summarize | Self::SplitOut => {
                LIST_VERSION
            }
            Self::StopError | Self::Respond => FLOW_VERSION,
            Self::MergeSql => 32,
            _ => VALUE_VERSION,
        }
    }
}

pub(crate) fn supports_item_transform(binding: &TransformBinding) -> bool {
    match binding.operation {
        TransformOp::Template => binding
            .template
            .as_deref()
            .is_some_and(|text| !text.contains("$node")),
        TransformOp::Pick
        | TransformOp::Rename
        | TransformOp::FilterArray
        | TransformOp::Sort
        | TransformOp::Limit
        | TransformOp::Dedupe
        | TransformOp::Summarize
        | TransformOp::SplitOut
        | TransformOp::MergeLists
        | TransformOp::MergeSql => true,
        _ => false,
    }
}

/// How `merge_lists` puts two lists together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeMode {
    /// The first list, then the second.
    Append,
    /// One merged row per pair that matches on the keys.
    Combine,
    /// Every row of the first list, merged with its matches when it has any.
    Enrich,
    /// The rows of the first list that have a match in the second.
    KeepMatches,
    /// The rows of the first list that have none.
    KeepNonMatches,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortOrder {
    #[default]
    Asc,
    Desc,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitFrom {
    #[default]
    First,
    Last,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AggregateFn {
    Count,
    CountUnique,
    Sum,
    Avg,
    Min,
    Max,
    Collect,
}

/// One column of a summary: `function` over `field`, written as `as`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Aggregation {
    pub function: AggregateFn,
    /// Not needed for `count`, which counts items.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(rename = "as")]
    pub name: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterMatch {
    #[default]
    Equals,
    Contains,
    Exists,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransformBinding {
    pub operation: TransformOp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keys: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mapping: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub array_path: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matcher: Option<FilterMatch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub defaults: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<SortOrder>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<LimitFrom>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aggregations: Option<Vec<Aggregation>>,
    /// Where a date, a text to hash or a text to encode is read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_path: Option<Vec<String>>,
    /// The end date of `date_diff`, or the second list of a two-list operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other_path: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    /// A fixed offset such as `-03:00`, or a zone name such as
    /// `America/Sao_Paulo` of the system's time zone database.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub utc_offset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<DateUnit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<DatePart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rounding: Option<Rounding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub algorithm: Option<HashAlgorithm>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<DigestEncoding>,
    /// The NAME of the environment variable that holds an HMAC key. Never the key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codec: Option<Codec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<MergeMode>,
    /// The HTTP status of a `respond` step, 200 to 599.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_code: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<ResponseType>,
    /// Response headers; a value may hold `{{input.…}}` placeholders.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<BTreeMap<String, String>>,
    /// The File Vault file a `respond` step sent as a file answers with: its
    /// id, as it is. Never a placeholder: that a published revision names the
    /// file is what allows the workflow's webhook to hand it over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_id: Option<String>,
    /// Whether the file is asked to be shown in place and not saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_inline: Option<bool>,
}

impl TransformBinding {
    /// The file this step allows its workflow's webhook to answer with: the
    /// one it names, when it is a `respond` step sent as a file.
    pub fn reply_file_id(&self) -> Option<&str> {
        (self.operation == TransformOp::Respond && self.content_type == Some(ResponseType::File))
            .then_some(self.file_id.as_deref())
            .flatten()
    }

    fn validate_flow_operation(&self) -> Result<()> {
        let template_ok = |limit: usize| {
            self.template.as_deref().is_none_or(|template| {
                valid_text(template, limit, true) && !contains_secret_material(template)
            })
        };
        if self.operation == TransformOp::StopError {
            if self.template.is_none() || !template_ok(MAX_STOP_MESSAGE) {
                return Err(Error::Invalid(
                    "stop_error requires a message of 1 to 500 characters without secret material"
                        .into(),
                ));
            }
            return Ok(());
        }
        if self
            .status_code
            .is_some_and(|code| !crate::webhook_response::valid_status(code))
        {
            return Err(Error::Invalid(
                "respond status_code must be 200 to 599".into(),
            ));
        }
        if self.content_type == Some(ResponseType::File) {
            // The file is the whole answer.
            if self.template.is_some() || self.value_path.is_some() {
                return Err(Error::Invalid(RESPOND_FILE_ALONE.into()));
            }
            if !self
                .file_id
                .as_deref()
                .is_some_and(|id| crate::model::valid_id(id) && !contains_secret_material(id))
            {
                return Err(Error::Invalid(RESPOND_FILE_ID.into()));
            }
        }
        if self.template.is_some() && self.value_path.is_some() {
            return Err(Error::Invalid(
                "respond takes its body from a template or from a value_path, not both".into(),
            ));
        }
        if !template_ok(MAX_TEMPLATE) {
            return Err(Error::Invalid(
                "respond template is empty, too large, or contains secret material".into(),
            ));
        }
        if self
            .value_path
            .as_deref()
            .is_some_and(|path| !crate::model::valid_payload_path(path))
        {
            return Err(Error::Invalid(
                "respond value_path must be 1 to 16 keys".into(),
            ));
        }
        if let Some(headers) = &self.headers {
            crate::webhook_response::validate_headers(headers)?;
        }
        Ok(())
    }

    fn validate_value_operation(&self) -> Result<()> {
        let name = self.operation.as_str();
        let invalid = |what: &str| Err(Error::Invalid(format!("{name} {what}")));
        let path_ok = |path: &Option<Vec<String>>| {
            path.as_deref()
                .is_some_and(crate::model::valid_payload_path)
        };
        if self.operation.reads_value() && !path_ok(&self.value_path) {
            return invalid("requires a value_path of 1 to 16 keys");
        }
        // A list keeps its place by default; every other result needs a name.
        let named = self.output_field.as_deref().is_some_and(valid_id);
        if !named && (self.operation != TransformOp::MergeLists || self.output_field.is_some()) {
            return invalid("requires a valid output_field");
        }
        if self
            .format
            .as_deref()
            .is_some_and(|format| format.is_empty() || format.len() > MAX_FORMAT)
        {
            return invalid("format must be 1 to 64 characters");
        }
        if let Some(Err(error)) = self.utc_offset.as_deref().map(crate::schedule_zone::zone) {
            return Err(Error::Invalid(format!(
                "utc_offset must be an offset such as -03:00 (up to 18 hours) or a time zone: {}",
                match error {
                    Error::Invalid(reason) => reason,
                    other => other.to_string(),
                }
            )));
        }
        let match_keys_ok = || {
            self.keys.as_deref().is_some_and(|keys| {
                (1..=MAX_MATCH_KEYS).contains(&keys.len()) && keys.iter().all(|key| valid_id(key))
            })
        };
        match self.operation {
            TransformOp::DateAdd if self.amount.is_none() || self.unit.is_none() => {
                invalid("requires an amount and a unit")
            }
            TransformOp::DateDiff if !path_ok(&self.other_path) || self.unit.is_none() => {
                invalid("requires an other_path of 1 to 16 keys and a unit")
            }
            TransformOp::DateExtract if self.part.is_none() => invalid("requires a part"),
            TransformOp::DateRound if self.unit.is_none() => invalid("requires a unit"),
            TransformOp::Hash
                if self
                    .key_env
                    .as_deref()
                    .is_some_and(|key| !crate::model_providers::valid_env_name(key)) =>
            {
                invalid("key_env must be the NAME of an environment variable")
            }
            TransformOp::Encode if self.codec.is_none() => invalid("requires a codec"),
            TransformOp::MergeLists | TransformOp::MergeSql | TransformOp::CompareLists
                if !path_ok(&self.other_path) =>
            {
                invalid("requires an other_path of 1 to 16 keys")
            }
            TransformOp::MergeSql => {
                if self.output_field.as_deref() == Some("transform_count") {
                    return invalid("requires an output_field distinct from transform_count");
                }
                if self.template.as_deref().is_some_and(|query| {
                    query.len() <= MAX_TEMPLATE
                        && valid_text(query, MAX_TEMPLATE, true)
                        && !contains_secret_material(query)
                }) {
                    Ok(())
                } else {
                    invalid(
                        "requires a nonempty SQL query of at most 8192 bytes without secret material",
                    )
                }
            }
            TransformOp::MergeLists if self.mode.is_none() => invalid("requires a mode"),
            TransformOp::MergeLists if self.mode != Some(MergeMode::Append) && !match_keys_ok() => {
                invalid("requires 1 to 8 keys to match rows on")
            }
            TransformOp::CompareLists if !match_keys_ok() => {
                invalid("requires 1 to 8 keys to match rows on")
            }
            _ => Ok(()),
        }
    }

    pub fn validate(&self) -> Result<()> {
        if (self.file_id.is_some() || self.file_inline.is_some())
            && !(self.operation == TransformOp::Respond
                && self.content_type == Some(ResponseType::File))
        {
            return Err(Error::Invalid(FILE_FIELDS_ELSEWHERE.into()));
        }
        if self.operation.reads_list()
            && !self
                .array_path
                .as_deref()
                .is_some_and(crate::model::valid_payload_path)
        {
            return Err(Error::Invalid(format!(
                "{} requires an array_path of 1 to 16 keys",
                self.operation.as_str()
            )));
        }
        if self.operation.min_schema() == VALUE_VERSION || self.operation == TransformOp::MergeSql {
            self.validate_value_operation()?;
        }
        if self.operation.min_schema() == FLOW_VERSION {
            self.validate_flow_operation()?;
        }
        let optional_field = |what: &str| match self.field.as_deref() {
            Some(field) if !valid_id(field) => {
                Err(Error::Invalid(format!("{what} field name is invalid")))
            }
            _ => Ok(()),
        };
        match self.operation {
            TransformOp::Sort => optional_field("sort")?,
            TransformOp::Limit => {
                if !self
                    .count
                    .is_some_and(|count| (1..=MAX_LIMIT).contains(&count))
                {
                    return Err(Error::Invalid(format!(
                        "limit requires a count from 1 to {MAX_LIMIT}"
                    )));
                }
            }
            TransformOp::Dedupe => {
                if let Some(keys) = &self.keys
                    && (keys.is_empty()
                        || keys.len() > MAX_KEYS
                        || keys.iter().any(|key| !valid_id(key)))
                {
                    return Err(Error::Invalid(
                        "dedupe keys must be 1 to 64 valid field names".into(),
                    ));
                }
            }
            TransformOp::Summarize => {
                if self
                    .group_by
                    .as_deref()
                    .is_some_and(|field| !valid_id(field))
                {
                    return Err(Error::Invalid("summarize group_by is invalid".into()));
                }
                let columns = self.aggregations.as_deref().unwrap_or(&[]);
                if columns.is_empty() || columns.len() > MAX_AGGREGATIONS {
                    return Err(Error::Invalid(format!(
                        "summarize requires 1 to {MAX_AGGREGATIONS} aggregations"
                    )));
                }
                let mut names = std::collections::BTreeSet::new();
                for column in columns {
                    let field_ok = match (&column.field, column.function) {
                        (None, AggregateFn::Count) => true,
                        (None, _) => false,
                        (Some(field), _) => valid_id(field),
                    };
                    if !field_ok
                        || !valid_id(&column.name)
                        || self.group_by.as_deref() == Some(column.name.as_str())
                        || !names.insert(column.name.as_str())
                    {
                        return Err(Error::Invalid(
                            "summarize aggregations need a field (except count) and distinct output names".into(),
                        ));
                    }
                }
            }
            TransformOp::SplitOut => {
                if !self.field.as_deref().is_some_and(valid_id) {
                    return Err(Error::Invalid(
                        "split_out requires the name of the list field to split".into(),
                    ));
                }
            }
            _ => {}
        }
        match self.operation {
            TransformOp::Pick => {
                let keys = self.keys.as_deref().unwrap_or(&[]);
                if keys.is_empty() || keys.len() > MAX_KEYS || keys.iter().any(|key| !valid_id(key))
                {
                    return Err(Error::Invalid("pick requires 1 to 64 valid keys".into()));
                }
            }
            TransformOp::Rename => {
                let mapping = self
                    .mapping
                    .as_ref()
                    .ok_or_else(|| Error::Invalid("rename requires a key mapping".into()))?;
                if mapping.is_empty()
                    || mapping.len() > MAX_KEYS
                    || mapping
                        .iter()
                        .any(|(from, to)| !valid_id(from) || !valid_id(to))
                {
                    return Err(Error::Invalid("rename mapping is invalid".into()));
                }
            }
            TransformOp::Template => {
                let template = self
                    .template
                    .as_deref()
                    .ok_or_else(|| Error::Invalid("template requires a format string".into()))?;
                if !valid_text(template, MAX_TEMPLATE, true) || contains_secret_material(template) {
                    return Err(Error::Invalid(
                        "template is empty, too large, or contains secret material".into(),
                    ));
                }
            }
            TransformOp::FilterArray => {
                if !self
                    .array_path
                    .as_deref()
                    .is_some_and(|path| (1..=MAX_PATH).contains(&path.len()))
                {
                    return Err(Error::Invalid(
                        "filter_array requires an array_path of 1 to 16 keys".into(),
                    ));
                }
                if !self.field.as_deref().is_some_and(valid_id) {
                    return Err(Error::Invalid("filter_array requires a field name".into()));
                }
            }
            TransformOp::Merge => {
                if !self.defaults.as_ref().is_some_and(Value::is_object) {
                    return Err(Error::Invalid(
                        "merge requires a JSON object of defaults".into(),
                    ));
                }
            }
            // The newer operations are checked above, by what they read.
            _ => {}
        }
        if let Some(field) = &self.output_field
            && !valid_id(field)
        {
            return Err(Error::Invalid("invalid transform output_field".into()));
        }
        Ok(())
    }
}

fn payload_at<'a>(input: &'a Payload, path: &[String]) -> Option<&'a Value> {
    crate::model::payload_at_path(input, path)
}

fn field_matches(
    item: &Value,
    field: &str,
    matcher: FilterMatch,
    expected: Option<&Value>,
) -> bool {
    let Some(object) = item.as_object() else {
        return false;
    };
    match matcher {
        FilterMatch::Exists => object.contains_key(field),
        FilterMatch::Equals => object.get(field) == expected,
        FilterMatch::Contains => {
            let Some(actual) = object.get(field) else {
                return false;
            };
            match (actual, expected) {
                (Value::String(text), Some(Value::String(needle))) => text.contains(needle),
                (Value::Array(items), Some(needle)) => items.iter().any(|item| item == needle),
                _ => false,
            }
        }
    }
}

/// Where a value sorts among values of other types: numbers, then text, then
/// booleans, then lists and objects; null and missing always come last.
fn type_rank(value: Option<&Value>) -> u8 {
    match value {
        Some(Value::Number(_)) => 0,
        Some(Value::String(_)) => 1,
        Some(Value::Bool(_)) => 2,
        Some(Value::Array(_) | Value::Object(_)) => 3,
        Some(Value::Null) | None => 4,
    }
}

fn compare_values(left: Option<&Value>, right: Option<&Value>) -> Ordering {
    match (left, right) {
        (Some(Value::Number(a)), Some(Value::Number(b))) => a
            .as_f64()
            .partial_cmp(&b.as_f64())
            .unwrap_or(Ordering::Equal),
        (Some(Value::String(a)), Some(Value::String(b))) => a.cmp(b),
        (Some(Value::Bool(a)), Some(Value::Bool(b))) => a.cmp(b),
        _ => type_rank(left).cmp(&type_rank(right)),
    }
}

fn is_blank(value: Option<&Value>) -> bool {
    matches!(value, None | Some(Value::Null))
}

/// The value an item is sorted, grouped or compared by: its `field` when it is
/// an object and a field is named, the item itself otherwise.
fn keyed<'a>(item: &'a Value, field: Option<&str>) -> Option<&'a Value> {
    match field {
        Some(field) => item.as_object().and_then(|object| object.get(field)),
        None => Some(item),
    }
}

fn number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        json!(value as i64)
    } else {
        serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number)
    }
}

fn aggregate(column: &Aggregation, items: &[&Value]) -> Value {
    let values: Vec<&Value> = items
        .iter()
        .filter_map(|item| keyed(item, column.field.as_deref()))
        .filter(|value| !value.is_null())
        .collect();
    let numbers: Vec<f64> = values.iter().filter_map(|value| value.as_f64()).collect();
    match column.function {
        AggregateFn::Count if column.field.is_none() => json!(items.len()),
        AggregateFn::Count => json!(values.len()),
        AggregateFn::CountUnique => {
            let mut seen: Vec<&Value> = Vec::new();
            for value in &values {
                if !seen.contains(value) {
                    seen.push(value);
                }
            }
            json!(seen.len())
        }
        AggregateFn::Sum => number(numbers.iter().sum()),
        AggregateFn::Avg if numbers.is_empty() => Value::Null,
        AggregateFn::Avg => number(numbers.iter().sum::<f64>() / numbers.len() as f64),
        AggregateFn::Min => values
            .iter()
            .min_by(|a, b| compare_values(Some(a), Some(b)))
            .map_or(Value::Null, |value| (*value).clone()),
        AggregateFn::Max => values
            .iter()
            .max_by(|a, b| compare_values(Some(a), Some(b)))
            .map_or(Value::Null, |value| (*value).clone()),
        AggregateFn::Collect => Value::Array(values.into_iter().cloned().collect()),
    }
}

/// The key a row is matched on: every key field, present and not null.
fn match_key<'a>(row: &'a Value, keys: &[String]) -> Option<Vec<&'a Value>> {
    keys.iter()
        .map(|key| row.get(key).filter(|value| !value.is_null()))
        .collect()
}

/// A row of the first list and a row of the second as one object; where both
/// have a field, the second list's value is kept.
fn merged_row(first: &Value, second: &Value) -> Value {
    let mut row = first.as_object().cloned().unwrap_or_default();
    if let Some(fields) = second.as_object() {
        for (key, value) in fields {
            row.insert(key.clone(), value.clone());
        }
    }
    Value::Object(row)
}

fn merge_row_limit() -> Error {
    Error::Invalid(format!(
        "merge_lists would produce more than {MAX_LIMIT} rows"
    ))
}

/// Bound the joined array before retaining each row; the entire step output
/// is still validated separately, including all its other fields.
fn push_merge_row(out: &mut Vec<Value>, bytes: &mut usize, row: Value) -> Result<()> {
    if out.len() >= MAX_LIMIT as usize {
        return Err(merge_row_limit());
    }
    let row_bytes = serde_json::to_vec(&row).map_or(usize::MAX, |encoded| encoded.len());
    let next = bytes
        .saturating_add(row_bytes)
        .saturating_add(usize::from(!out.is_empty()));
    if next > crate::model::MAX_PAYLOAD_BYTES {
        return Err(Error::Invalid(format!(
            "merge_lists joined rows exceed {} bytes",
            crate::model::MAX_PAYLOAD_BYTES
        )));
    }
    *bytes = next;
    out.push(row);
    Ok(())
}

fn merge_lists(
    binding: &TransformBinding,
    first: &[Value],
    second: &[Value],
) -> Result<Vec<Value>> {
    let mode = binding.mode.unwrap_or(MergeMode::Append);
    let keys = binding.keys.as_deref().unwrap_or(&[]);
    let mut out = Vec::new();
    let mut bytes = 2; // The JSON array's brackets.
    if mode == MergeMode::Append {
        if first.len().saturating_add(second.len()) > MAX_LIMIT as usize {
            return Err(merge_row_limit());
        }
        for row in first.iter().chain(second) {
            push_merge_row(&mut out, &mut bytes, row.clone())?;
        }
        return Ok(out);
    }
    let mut partners = HashMap::<Vec<&Value>, Vec<&Value>>::with_capacity(second.len());
    for row in second {
        if let Some(key) = match_key(row, keys) {
            partners.entry(key).or_default().push(row);
        }
    }
    for row in first {
        let matches = match_key(row, keys)
            .and_then(|key| partners.get(&key))
            .map_or(&[][..], Vec::as_slice);
        match mode {
            MergeMode::Combine | MergeMode::Enrich => {
                for other in matches {
                    push_merge_row(&mut out, &mut bytes, merged_row(row, other))?;
                }
                if mode == MergeMode::Enrich && matches.is_empty() {
                    push_merge_row(&mut out, &mut bytes, row.clone())?;
                }
            }
            MergeMode::KeepMatches => {
                if !matches.is_empty() {
                    push_merge_row(&mut out, &mut bytes, row.clone())?;
                }
            }
            MergeMode::KeepNonMatches => {
                if matches.is_empty() {
                    push_merge_row(&mut out, &mut bytes, row.clone())?;
                }
            }
            MergeMode::Append => unreachable!("append handled before matching"),
        }
    }
    Ok(out)
}

/// Rows only in the first list, only in the second, the same in both, and
/// different (matched on the keys, compared whole).
fn compare_lists(binding: &TransformBinding, first: &[Value], second: &[Value]) -> Value {
    let keys = binding.keys.as_deref().unwrap_or(&[]);
    let first_keys: Vec<Option<Vec<&Value>>> =
        first.iter().map(|row| match_key(row, keys)).collect();
    let second_keys: Vec<Option<Vec<&Value>>> =
        second.iter().map(|row| match_key(row, keys)).collect();
    let (mut only_first, mut same, mut different) = (Vec::new(), Vec::new(), Vec::new());
    for (row, key) in first.iter().zip(&first_keys) {
        let partner = second
            .iter()
            .zip(&second_keys)
            .find(|(_, other)| key.is_some() && *other == key)
            .map(|(other, _)| other);
        match partner {
            None => only_first.push(row.clone()),
            Some(other) if other == row => same.push(row.clone()),
            Some(other) => different.push(json!({ "first": row, "second": other })),
        }
    }
    let only_second: Vec<Value> = second
        .iter()
        .zip(&second_keys)
        .filter(|(_, key)| key.is_none() || !first_keys.contains(key))
        .map(|(row, _)| row.clone())
        .collect();
    json!({
        "only_in_first": only_first,
        "only_in_second": only_second,
        "same": same,
        "different": different,
    })
}

fn list_at(binding: &TransformBinding, input: &Payload, path: &[String]) -> Result<Vec<Value>> {
    // A list operation on something that is not a list is a mistake in the
    // workflow, not an empty result.
    match payload_at(input, path) {
        Some(Value::Array(items)) => Ok(items.clone()),
        _ => Err(Error::Invalid(format!(
            "{} found no list at {}",
            binding.operation.as_str(),
            path.join(".")
        ))),
    }
}

fn date_at(binding: &TransformBinding, input: &Payload, path: &[String]) -> Result<Moment> {
    let moment = payload_at(input, path)
        .and_then(crate::datetime::parse)
        .ok_or_else(|| {
            Error::Invalid(format!(
                "{} found no date at {}",
                binding.operation.as_str(),
                path.join(".")
            ))
        })?;
    Ok(match zone_of(binding) {
        Some(zone) => moment.in_zone(&zone),
        None => moment,
    })
}

/// The operations whose result depends on the zone they are read in.
fn reads_a_clock(operation: TransformOp) -> bool {
    matches!(
        operation,
        TransformOp::DateNow
            | TransformOp::DateFormat
            | TransformOp::DateAdd
            | TransformOp::DateDiff
            | TransformOp::DateExtract
            | TransformOp::DateRound
    )
}

/// The offset or time zone a date operation was given.
fn zone_of(binding: &TransformBinding) -> Option<Zone> {
    binding
        .utc_offset
        .as_deref()
        .and_then(|name| crate::schedule_zone::zone(name).ok())
}

fn written(binding: &TransformBinding, moment: Moment) -> Value {
    json!(match binding.format.as_deref() {
        Some(pattern) => crate::datetime::format(moment, pattern),
        None => crate::datetime::to_iso(moment),
    })
}

/// The operations that read one value (or none) and write one result.
fn apply_value(binding: &TransformBinding, input: &Payload) -> Result<Value> {
    let name = binding.operation.as_str();
    let path = binding.value_path.as_deref().unwrap_or(&[]);
    let out_of_range = || Error::Invalid(format!("{name} left the years 1 to 9999"));
    Ok(match binding.operation {
        TransformOp::DateNow => {
            let now = crate::datetime::now();
            written(binding, now.in_zone(&zone_of(binding).unwrap_or(Zone::UTC)))
        }
        TransformOp::DateFormat => written(binding, date_at(binding, input, path)?),
        TransformOp::DateAdd => {
            let moment = date_at(binding, input, path)?;
            let unit = binding.unit.unwrap_or(DateUnit::Day);
            let amount = binding.amount.unwrap_or(0);
            // In a time zone, hours and less are that long; a day and more
            // keep the time of day on the zone's clock.
            let moved = match zone_of(binding) {
                Some(zone) => crate::datetime::add_in(moment, amount, unit, &zone),
                None => crate::datetime::add(moment, amount, unit),
            }
            .ok_or_else(out_of_range)?;
            written(binding, moved)
        }
        TransformOp::DateDiff => {
            let start = date_at(binding, input, path)?;
            let end = date_at(binding, input, binding.other_path.as_deref().unwrap_or(&[]))?;
            let unit = binding.unit.unwrap_or(DateUnit::Day);
            match zone_of(binding) {
                Some(zone) => crate::datetime::diff_in(start, end, unit, &zone),
                None => crate::datetime::diff(start, end, unit),
            }
        }
        TransformOp::DateExtract => crate::datetime::extract(
            date_at(binding, input, path)?,
            binding.part.unwrap_or(DatePart::Year),
        ),
        TransformOp::DateRound => {
            let moment = date_at(binding, input, path)?;
            let rounded = crate::datetime::round(
                moment,
                binding.unit.unwrap_or(DateUnit::Day),
                binding.rounding.unwrap_or(Rounding::Down),
            )
            .ok_or_else(out_of_range)?;
            written(
                binding,
                match zone_of(binding) {
                    Some(zone) => rounded.on_clock_of(&zone),
                    None => rounded,
                },
            )
        }
        TransformOp::Hash => {
            // A text is hashed as its UTF-8 bytes; anything else as its compact JSON.
            let message = match payload_at(input, path) {
                Some(Value::String(text)) => text.clone().into_bytes(),
                Some(Value::Null) | None => {
                    return Err(Error::Invalid(format!(
                        "hash found nothing at {}",
                        path.join(".")
                    )));
                }
                Some(other) => serde_json::to_vec(other).unwrap_or_default(),
            };
            let algorithm = binding.algorithm.unwrap_or(HashAlgorithm::Sha256);
            let digest = match binding.key_env.as_deref() {
                Some(name) => {
                    let key = std::env::var(name).ok().filter(|key| !key.is_empty());
                    let key = key.ok_or_else(|| {
                        Error::Invalid(format!("hash key variable {name} is not set"))
                    })?;
                    algorithm.hmac(key.as_bytes(), &message)
                }
                None => algorithm.digest(&message),
            };
            json!(
                binding
                    .encoding
                    .unwrap_or(DigestEncoding::Hex)
                    .write(&digest)
            )
        }
        TransformOp::Encode => {
            let codec = binding.codec.unwrap_or(Codec::Base64Encode);
            let text = payload_at(input, path)
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    Error::Invalid(format!("encode found no text at {}", path.join(".")))
                })?;
            json!(codec.apply(text).ok_or_else(|| {
                Error::Invalid(format!(
                    "encode could not read the text at {}",
                    path.join(".")
                ))
            })?)
        }
        TransformOp::Uuid => json!(crate::transform_codec::uuid_v4().map_err(|_| {
            Error::Invalid("uuid could not read the system's random source".into())
        })?),
        _ => Value::Null,
    })
}

/// The list operations: each reads the array at `array_path` and returns the
/// value written back (a list, or one object for a summary without groups).
fn apply_list(binding: &TransformBinding, items: Vec<Value>) -> Value {
    let field = binding.field.as_deref();
    match binding.operation {
        TransformOp::Sort => {
            let mut items = items;
            let descending = binding.order == Some(SortOrder::Desc);
            // Stable, and blanks stay last in both directions.
            items.sort_by(|a, b| {
                let (a, b) = (keyed(a, field), keyed(b, field));
                match (is_blank(a), is_blank(b)) {
                    (true, true) => Ordering::Equal,
                    (true, false) => Ordering::Greater,
                    (false, true) => Ordering::Less,
                    (false, false) if descending => compare_values(b, a),
                    (false, false) => compare_values(a, b),
                }
            });
            Value::Array(items)
        }
        TransformOp::Limit => {
            let count = binding.count.unwrap_or(1) as usize;
            let skip = match binding.from.unwrap_or_default() {
                LimitFrom::First => 0,
                LimitFrom::Last => items.len().saturating_sub(count),
            };
            Value::Array(items.into_iter().skip(skip).take(count).collect())
        }
        TransformOp::Dedupe => {
            let keys = binding.keys.as_deref();
            let identity = |item: &Value| match keys {
                Some(keys) => Value::Array(
                    keys.iter()
                        .map(|key| keyed(item, Some(key)).cloned().unwrap_or(Value::Null))
                        .collect(),
                ),
                None => item.clone(),
            };
            let mut seen: Vec<Value> = Vec::new();
            let mut kept = Vec::new();
            for item in items {
                let id = identity(&item);
                if !seen.contains(&id) {
                    seen.push(id);
                    kept.push(item);
                }
            }
            Value::Array(kept)
        }
        TransformOp::Summarize => {
            let columns = binding.aggregations.as_deref().unwrap_or(&[]);
            let summary = |group: Option<(&str, &Value)>, members: &[&Value]| {
                let mut row = Map::new();
                if let Some((name, value)) = group {
                    row.insert(name.to_owned(), value.clone());
                }
                for column in columns {
                    row.insert(column.name.clone(), aggregate(column, members));
                }
                Value::Object(row)
            };
            let Some(group_by) = binding.group_by.as_deref() else {
                return summary(None, &items.iter().collect::<Vec<_>>());
            };
            // Groups keep the order in which their first item appears.
            let mut groups: Vec<(Value, Vec<&Value>)> = Vec::new();
            for item in &items {
                let key = keyed(item, Some(group_by)).cloned().unwrap_or(Value::Null);
                match groups.iter_mut().find(|(existing, _)| *existing == key) {
                    Some((_, members)) => members.push(item),
                    None => groups.push((key, vec![item])),
                }
            }
            Value::Array(
                groups
                    .iter()
                    .map(|(key, members)| summary(Some((group_by, key)), members))
                    .collect(),
            )
        }
        TransformOp::SplitOut => {
            let field = field.unwrap_or_default();
            let mut rows = Vec::new();
            for item in items {
                let Some(object) = item.as_object() else {
                    rows.push(item);
                    continue;
                };
                match object.get(field) {
                    // One row per element, the other fields repeated.
                    Some(Value::Array(elements)) => {
                        for element in elements {
                            let mut row = object.clone();
                            row.insert(field.to_owned(), element.clone());
                            rows.push(Value::Object(row));
                        }
                    }
                    _ => rows.push(item),
                }
            }
            Value::Array(rows)
        }
        _ => Value::Array(items),
    }
}

pub fn apply_transform(
    binding: &TransformBinding,
    vars: &BTreeMap<String, String>,
    input: &Payload,
) -> Result<Payload> {
    let output = transform(binding, vars, input)?;
    check_output(&output)?;
    Ok(output)
}

/// Transforms a step's input with the run's other outputs in reach of its
/// expressions. `scoped` is `original` plus that scope; the scope is taken
/// out again before the result is measured, for it is context the step read,
/// not something it produced, and can be several times the size of the result.
pub fn apply_scoped_transform(
    binding: &TransformBinding,
    vars: &BTreeMap<String, String>,
    original: &Payload,
    scoped: &Payload,
) -> Result<Payload> {
    let mut output = transform(binding, vars, scoped)?;
    strip_expression_scope(&mut output, original, scoped);
    check_output(&output)?;
    Ok(output)
}

fn check_output(output: &Payload) -> Result<()> {
    let encoded = serde_json::to_string(output).unwrap_or_default();
    if contains_secret_material(&encoded) {
        return Err(Error::Invalid(
            "transform output cannot include secret material".into(),
        ));
    }
    crate::model::validate_payload(output)
}

fn transform(
    binding: &TransformBinding,
    vars: &BTreeMap<String, String>,
    input: &Payload,
) -> Result<Payload> {
    binding.validate()?;
    // A date operation that names no zone reads the clock of its workflow.
    let zoned;
    let binding = match crate::workflow_zone::name_in(vars) {
        Some(zone) if binding.utc_offset.is_none() && reads_a_clock(binding.operation) => {
            zoned = TransformBinding {
                utc_offset: Some(zone.to_owned()),
                ..binding.clone()
            };
            &zoned
        }
        _ => binding,
    };
    let mut output = input.clone();
    match binding.operation {
        TransformOp::Pick => {
            let keys = binding.keys.as_deref().unwrap_or(&[]);
            let mut picked = Map::new();
            for key in keys {
                if let Some(value) = input.get(key) {
                    picked.insert(key.clone(), value.clone());
                }
            }
            output = picked;
        }
        TransformOp::Rename => {
            if let Some(mapping) = &binding.mapping {
                for (from, to) in mapping {
                    if let Some(value) = output.remove(from) {
                        output.insert(to.clone(), value);
                    }
                }
            }
        }
        TransformOp::Template => {
            let template = binding.template.as_deref().unwrap_or("");
            let rendered = interpolate(template, vars, input)?;
            let field = binding.output_field.as_deref().unwrap_or("transformed");
            if let Ok(parsed) = serde_json::from_str::<Value>(&rendered)
                && parsed.is_object()
            {
                if let Some(object) = parsed.as_object() {
                    output.extend(object.clone());
                }
            } else {
                output.insert(field.to_owned(), Value::String(rendered));
            }
        }
        TransformOp::FilterArray => {
            let path = binding.array_path.as_deref().unwrap_or(&[]);
            let field = binding.field.as_deref().unwrap_or("");
            let matcher = binding.matcher.unwrap_or_default();
            let items = payload_at(input, path)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let filtered: Vec<Value> = items
                .into_iter()
                .filter(|item| field_matches(item, field, matcher, binding.value.as_ref()))
                .collect();
            let target = binding
                .output_field
                .clone()
                .unwrap_or_else(|| path.last().cloned().unwrap_or_else(|| "items".into()));
            output.insert(target, Value::Array(filtered));
        }
        TransformOp::Merge => {
            if let Some(Value::Object(defaults)) = &binding.defaults {
                let interpolated =
                    interpolate_value(&Value::Object(defaults.clone()), vars, input)?;
                if let Value::Object(map) = interpolated {
                    for (key, value) in map {
                        output.entry(key).or_insert(value);
                    }
                }
            }
        }
        TransformOp::Sort
        | TransformOp::Limit
        | TransformOp::Dedupe
        | TransformOp::Summarize
        | TransformOp::SplitOut => {
            let path = binding.array_path.as_deref().unwrap_or(&[]);
            let items = list_at(binding, input, path)?;
            let before = items.len();
            let result = apply_list(binding, items);
            let after = result.as_array().map_or(1, Vec::len);
            let target = binding
                .output_field
                .clone()
                .unwrap_or_else(|| path.last().cloned().unwrap_or_else(|| "items".into()));
            output.insert(target, result);
            output.insert(
                "transform_count".into(),
                json!({ "in": before, "out": after }),
            );
        }
        TransformOp::MergeLists | TransformOp::MergeSql | TransformOp::CompareLists => {
            let path = binding.array_path.as_deref().unwrap_or(&[]);
            let first = list_at(binding, input, path)?;
            let second = list_at(binding, input, binding.other_path.as_deref().unwrap_or(&[]))?;
            let target = binding
                .output_field
                .clone()
                .unwrap_or_else(|| path.last().cloned().unwrap_or_else(|| "items".into()));
            let mut count = json!({ "in": first.len(), "other": second.len() });
            let result = match binding.operation {
                TransformOp::CompareLists => {
                    let report = compare_lists(binding, &first, &second);
                    for part in ["only_in_first", "only_in_second", "same", "different"] {
                        count[part] = json!(report[part].as_array().map_or(0, Vec::len));
                    }
                    report
                }
                operation => {
                    let rows = if operation == TransformOp::MergeSql {
                        sql::merge(
                            binding.template.as_deref().unwrap_or_default(),
                            &first,
                            &second,
                        )?
                    } else {
                        merge_lists(binding, &first, &second)?
                    };
                    count["out"] = json!(rows.len());
                    Value::Array(rows)
                }
            };
            output.insert(target, result);
            output.insert("transform_count".into(), count);
        }
        TransformOp::StopError => {
            let message = interpolate(binding.template.as_deref().unwrap_or(""), vars, input)?;
            let message = message.trim();
            if message.is_empty() {
                return Err(Error::Invalid("stop_error wrote an empty message".into()));
            }
            output.insert(STOP_KEY.into(), json!(message));
        }
        TransformOp::Respond => {
            let body = match (&binding.template, &binding.value_path) {
                (Some(template), _) => Some(json!(interpolate(template, vars, input)?)),
                (None, Some(path)) => Some(payload_at(input, path).cloned().ok_or_else(|| {
                    Error::Invalid(format!("respond found nothing at {}", path.join(".")))
                })?),
                (None, None) => None,
            };
            // A body built from a template is text unless the step says otherwise.
            let kind = binding
                .content_type
                .unwrap_or(if binding.template.is_some() {
                    ResponseType::Text
                } else {
                    ResponseType::Json
                });
            let response = if kind == ResponseType::File {
                crate::webhook_response::build_file(
                    binding.status_code.unwrap_or(200),
                    binding.headers.as_ref(),
                    binding.file_id.as_deref().unwrap_or_default(),
                    binding.file_inline.unwrap_or(false),
                    vars,
                    input,
                )?
            } else {
                crate::webhook_response::build(
                    binding.status_code.unwrap_or(200),
                    kind,
                    binding.headers.as_ref(),
                    body,
                    vars,
                    input,
                )?
            };
            output.insert(RESPONSE_KEY.into(), response);
        }
        TransformOp::DateNow
        | TransformOp::DateFormat
        | TransformOp::DateAdd
        | TransformOp::DateDiff
        | TransformOp::DateExtract
        | TransformOp::DateRound
        | TransformOp::Hash
        | TransformOp::Encode
        | TransformOp::Uuid => {
            let result = apply_value(binding, input)?;
            let target = binding
                .output_field
                .clone()
                .unwrap_or_else(|| "transformed".into());
            output.insert(target, result);
        }
    }
    output.insert("kind".into(), json!("transform"));
    output.insert(
        "transform_operation".into(),
        json!(binding.operation.as_str()),
    );
    Ok(output)
}

impl SqliteStore {
    pub fn execute_transform_claim(&mut self, claim: &crate::model::Claim, now: i64) -> Result<()> {
        if crate::workflow_pin::is_pinned(&claim.node) {
            let output = crate::workflow_pin::pinned_payload(&claim.node)?;
            return self.finish(claim, &output, now);
        }
        let view = crate::ports::ExecutionQueue::run(self, claim.run_id)?;
        let workflow =
            crate::ports::WorkflowStore::revision(self, &view.workflow_id, Some(view.revision))?
                .workflow;
        let dry_run =
            crate::permission::is_plan(crate::permission::effective_mode(&workflow, &claim.node));
        let binding =
            claim.node.transform.as_ref().ok_or_else(|| {
                Error::Invalid("transform nodes require a transform binding".into())
            })?;
        let vars = self.vars_for_run(claim.run_id)?;
        if claim.item_mode {
            let output = crate::workflow_items::transform(&claim.input, |payload| {
                apply_transform(binding, &vars, payload)
            });
            return match output {
                Ok(output) => self.finish(claim, &output, now),
                Err(error) => self.fail_with_reason(
                    claim,
                    crate::ports::Failure::InvalidOutput,
                    &error.to_string(),
                    now,
                ),
            };
        }
        let scoped = self.scoped_input_for_run(claim.run_id, &claim.input);
        match apply_scoped_transform(binding, &vars, &claim.input, &scoped) {
            Ok(mut output) => {
                if dry_run {
                    output.insert("planned".into(), Value::Bool(true));
                } else if binding.operation == TransformOp::StopError {
                    // The run stops here on purpose, with the message as the reason.
                    let message = output.get(STOP_KEY).and_then(Value::as_str).unwrap_or("");
                    return self.fail_with_reason(
                        claim,
                        crate::ports::Failure::Stopped,
                        message,
                        now,
                    );
                }
                if let Some(file_id) = crate::webhook_response::file_of(&output) {
                    // The step answers with a file: it has to be one of this
                    // workflow's workspace now, so that a wrong id is a failed
                    // step the author sees and not a reply the caller gets.
                    // Looking is no effect, so a planned step looks too.
                    let there = self
                        .workflow_workspace_id(&view.workflow_id)
                        .and_then(|workspace| self.workspace_file(&file_id, Some(&workspace)));
                    if there.is_err() {
                        return self.fail_with_reason(
                            claim,
                            crate::ports::Failure::InvalidOutput,
                            RESPOND_FILE_MISSING,
                            now,
                        );
                    }
                }
                self.finish(claim, &output, now)
            }
            Err(error) => self.fail_with_reason(
                claim,
                crate::ports::Failure::InvalidOutput,
                &error.to_string(),
                now,
            ),
        }
    }
}

pub fn planned_transform(
    store: &SqliteStore,
    workflow_id: &str,
    node: &Node,
    input: Payload,
) -> Result<Payload> {
    if node.kind != NodeKind::Transform {
        return Err(Error::Invalid("expected a transform node".into()));
    }
    let binding = node
        .transform
        .as_ref()
        .ok_or_else(|| Error::Invalid("transform nodes require a transform binding".into()))?;
    let vars = store.vars_for_workflow(workflow_id)?;
    let scoped = store.scoped_input_for_workflow(workflow_id, &input);
    let mut output = apply_scoped_transform(binding, &vars, &input, &scoped)?;
    output.insert("planned".into(), Value::Bool(true));
    output.insert("node_id".into(), Value::String(node.id.clone()));
    crate::model::validate_payload(&output)?;
    Ok(output)
}

pub fn planned_transform_tx(
    tx: &rusqlite::Transaction<'_>,
    node: &Node,
    input: Payload,
    run: i64,
) -> Result<Payload> {
    let binding = node
        .transform
        .as_ref()
        .ok_or_else(|| Error::Invalid("transform nodes require a transform binding".into()))?;
    let vars = crate::workspace_vars::vars_for_run_tx(tx, run)?;
    let mut output = apply_transform(binding, &vars, &input)?;
    output.insert("planned".into(), Value::Bool(true));
    output.insert("node_id".into(), Value::String(node.id.clone()));
    crate::model::validate_payload(&output)?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn binding(operation: &str, rest: Value) -> TransformBinding {
        let mut document = rest.as_object().cloned().unwrap_or_default();
        document.insert("operation".into(), json!(operation));
        serde_json::from_value(Value::Object(document)).unwrap()
    }

    fn run(operation: &str, rest: Value, input: Value) -> Result<Payload> {
        let binding: TransformBinding = {
            let mut document = rest.as_object().cloned().unwrap_or_default();
            document.insert("operation".into(), json!(operation));
            serde_json::from_value(Value::Object(document))
                .map_err(|_| Error::Invalid("shape".into()))?
        };
        apply_transform(&binding, &BTreeMap::new(), input.as_object().unwrap())
    }

    #[test]
    fn a_result_named_like_a_node_outlives_the_scope_that_is_stripped() {
        let original = json!({"orders": [3, 1, 2]}).as_object().unwrap().clone();
        // What a second run of the same workflow sees: every node's last output, by id.
        let mut scoped = original.clone();
        let earlier = json!({"kind": "transform", "top": [9]});
        scoped.insert("top".into(), earlier.clone());
        scoped.insert("other".into(), json!({"note": "from another node"}));
        scoped.insert("trigger".into(), json!({"orders": [3, 1, 2]}));
        scoped.insert(
            "$node".into(),
            json!({"top": earlier, "other": {"note": "from another node"}}),
        );

        let limit = binding(
            "limit",
            json!({"array_path": ["orders"], "count": 1, "output_field": "top"}),
        );
        let mut output = apply_transform(&limit, &BTreeMap::new(), &scoped).unwrap();
        strip_expression_scope(&mut output, &original, &scoped);
        assert_eq!(output["top"], json!([3]), "the step's own result stays");
        assert!(
            !output.contains_key("other")
                && !output.contains_key("$node")
                && !output.contains_key("trigger")
        );

        // A key the scope added and the step did not write is still removed.
        let sort = binding("sort", json!({"array_path": ["orders"]}));
        let mut output = apply_transform(&sort, &BTreeMap::new(), &scoped).unwrap();
        strip_expression_scope(&mut output, &original, &scoped);
        assert!(!output.contains_key("top") && !output.contains_key("other"));
        assert_eq!(output["orders"], json!([1, 2, 3]));
    }

    #[test]
    fn list_operations_need_schema_27_and_the_older_ones_do_not() {
        for (operation, schema) in [
            (TransformOp::Pick, 14),
            (TransformOp::FilterArray, 14),
            (TransformOp::Sort, 27),
            (TransformOp::Limit, 27),
            (TransformOp::Dedupe, 27),
            (TransformOp::Summarize, 27),
            (TransformOp::SplitOut, 27),
        ] {
            assert_eq!(operation.min_schema(), schema, "{}", operation.as_str());
        }
    }

    #[test]
    fn sort_is_stable_typed_and_keeps_blanks_last() {
        let input = json!({"rows": [
            {"n": 10, "tag": "b"}, {"n": 2, "tag": "a"}, {"tag": "none"}, {"n": null, "tag": "null"},
            {"n": 2, "tag": "c"}, {"n": "text", "tag": "s"}, {"n": 2.5, "tag": "d"}
        ]});
        let tags = |output: &Payload| -> Vec<String> {
            output["rows"]
                .as_array()
                .unwrap()
                .iter()
                .map(|row| row["tag"].as_str().unwrap().to_owned())
                .collect()
        };
        let asc = run(
            "sort",
            json!({"array_path": ["rows"], "field": "n"}),
            input.clone(),
        )
        .unwrap();
        assert_eq!(tags(&asc), ["a", "c", "d", "b", "s", "none", "null"]);
        let desc = run(
            "sort",
            json!({"array_path": ["rows"], "field": "n", "order": "desc"}),
            input,
        )
        .unwrap();
        assert_eq!(tags(&desc), ["s", "b", "d", "a", "c", "none", "null"]);
        assert_eq!(asc["transform_count"], json!({"in": 7, "out": 7}));

        let scalars = run(
            "sort",
            json!({"array_path": ["v"], "output_field": "sorted"}),
            json!({"v": [3, 1, 20, 2]}),
        )
        .unwrap();
        assert_eq!(scalars["sorted"], json!([1, 2, 3, 20]));
        assert_eq!(scalars["v"], json!([3, 1, 20, 2]));
    }

    #[test]
    fn limit_and_dedupe_keep_the_first_of_each() {
        let input = json!({"data": {"rows": [1, 2, 2, 3, 1, 4]}});
        let first = run(
            "limit",
            json!({"array_path": ["data", "rows"], "count": 2}),
            input.clone(),
        )
        .unwrap();
        assert_eq!(first["rows"], json!([1, 2]));
        let last = run(
            "limit",
            json!({"array_path": ["data", "rows"], "count": 2, "from": "last"}),
            input.clone(),
        )
        .unwrap();
        assert_eq!(last["rows"], json!([1, 4]));
        let all = run(
            "limit",
            json!({"array_path": ["data", "rows"], "count": 50}),
            input.clone(),
        )
        .unwrap();
        assert_eq!(all["rows"].as_array().unwrap().len(), 6);
        let unique = run("dedupe", json!({"array_path": ["data", "rows"]}), input).unwrap();
        assert_eq!(unique["rows"], json!([1, 2, 3, 4]));

        let people = json!({"people": [
            {"email": "a@x.io", "name": "A", "n": 1}, {"email": "b@x.io", "name": "B", "n": 2},
            {"email": "a@x.io", "name": "A again", "n": 3}, {"name": "no email", "n": 4}, {"name": "no email 2", "n": 5}
        ]});
        let by_email = run(
            "dedupe",
            json!({"array_path": ["people"], "keys": ["email"]}),
            people,
        )
        .unwrap();
        let kept: Vec<i64> = by_email["people"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["n"].as_i64().unwrap())
            .collect();
        assert_eq!(kept, [1, 2, 4]);
    }

    #[test]
    fn summarize_groups_in_order_of_appearance() {
        let input = json!({"orders": [
            {"city": "Recife", "total": 10, "sku": "a"}, {"city": "Lisboa", "total": 5.5, "sku": "b"},
            {"city": "Recife", "total": 30, "sku": "a"}, {"city": "Recife", "total": null, "sku": "c"},
            {"total": 1, "sku": "d"}
        ]});
        let grouped = run("summarize", json!({"array_path": ["orders"], "group_by": "city", "output_field": "by_city", "aggregations": [
            {"function": "count", "as": "orders"}, {"function": "count", "field": "total", "as": "priced"},
            {"function": "sum", "field": "total", "as": "revenue"}, {"function": "avg", "field": "total", "as": "average"},
            {"function": "min", "field": "total", "as": "smallest"}, {"function": "max", "field": "total", "as": "largest"},
            {"function": "count_unique", "field": "sku", "as": "skus"}, {"function": "collect", "field": "sku", "as": "list"}
        ]}), input.clone()).unwrap();
        assert_eq!(
            grouped["by_city"],
            json!([
                {"city": "Recife", "orders": 3, "priced": 2, "revenue": 40, "average": 20, "smallest": 10, "largest": 30, "skus": 2, "list": ["a", "a", "c"]},
                {"city": "Lisboa", "orders": 1, "priced": 1, "revenue": 5.5, "average": 5.5, "smallest": 5.5, "largest": 5.5, "skus": 1, "list": ["b"]},
                {"city": null, "orders": 1, "priced": 1, "revenue": 1, "average": 1, "smallest": 1, "largest": 1, "skus": 1, "list": ["d"]}
            ])
        );
        assert_eq!(grouped["transform_count"], json!({"in": 5, "out": 3}));

        let whole = run("summarize", json!({"array_path": ["orders"], "output_field": "totals", "aggregations": [
            {"function": "sum", "field": "total", "as": "revenue"}, {"function": "avg", "field": "missing", "as": "nothing"}
        ]}), input).unwrap();
        assert_eq!(whole["totals"], json!({"revenue": 46.5, "nothing": null}));
    }

    #[test]
    fn split_out_makes_one_row_per_element() {
        let input = json!({"orders": [
            {"id": 1, "lines": ["a", "b"]}, {"id": 2, "lines": []}, {"id": 3, "lines": "one"}, {"id": 4}, 7
        ]});
        let rows = run(
            "split_out",
            json!({"array_path": ["orders"], "field": "lines"}),
            input,
        )
        .unwrap();
        assert_eq!(
            rows["orders"],
            json!([
                {"id": 1, "lines": "a"}, {"id": 1, "lines": "b"}, {"id": 3, "lines": "one"}, {"id": 4}, 7
            ])
        );
        assert_eq!(rows["transform_count"], json!({"in": 5, "out": 5}));
    }

    #[test]
    fn a_list_operation_refuses_what_is_not_a_list_and_a_bad_binding() {
        assert!(
            run(
                "sort",
                json!({"array_path": ["rows"]}),
                json!({"rows": {"a": 1}})
            )
            .is_err()
        );
        assert!(
            run(
                "limit",
                json!({"array_path": ["missing"], "count": 1}),
                json!({"rows": []})
            )
            .is_err()
        );
        for (operation, rest) in [
            ("sort", json!({})),
            ("sort", json!({"array_path": ["rows"], "field": "no good"})),
            ("limit", json!({"array_path": ["rows"]})),
            ("limit", json!({"array_path": ["rows"], "count": 0})),
            ("limit", json!({"array_path": ["rows"], "count": 10_001})),
            ("dedupe", json!({"array_path": ["rows"], "keys": []})),
            ("summarize", json!({"array_path": ["rows"]})),
            (
                "summarize",
                json!({"array_path": ["rows"], "aggregations": [{"function": "sum", "as": "x"}]}),
            ),
            (
                "summarize",
                json!({"array_path": ["rows"], "group_by": "x", "aggregations": [{"function": "count", "as": "x"}]}),
            ),
            (
                "summarize",
                json!({"array_path": ["rows"], "aggregations": [{"function": "count", "as": "n"}, {"function": "count", "as": "n"}]}),
            ),
            ("split_out", json!({"array_path": ["rows"]})),
        ] {
            assert!(
                run(operation, rest.clone(), json!({"rows": []})).is_err(),
                "{operation} {rest}"
            );
        }
        // Unknown options are refused, as before.
        assert!(
            serde_json::from_value::<TransformBinding>(
                json!({"operation": "sort", "array_path": ["rows"], "direction": "up"})
            )
            .is_err()
        );
        // A result that would carry secret material is refused like any transform output.
        let leaked = run(
            "limit",
            json!({"array_path": ["rows"], "count": 1}),
            json!({"rows": ["authorization: yes"]}),
        );
        assert!(leaked.is_err());
    }

    #[test]
    fn pick_rename_and_filter_are_deterministic() {
        let input = json!({
            "keep": 1,
            "drop": 2,
            "items": [
                {"name": "alpha", "ok": true},
                {"name": "beta", "ok": false}
            ]
        })
        .as_object()
        .unwrap()
        .clone();
        let pick = TransformBinding {
            operation: TransformOp::Pick,
            keys: Some(vec!["keep".into()]),
            mapping: None,
            template: None,
            array_path: None,
            field: None,
            matcher: None,
            value: None,
            defaults: None,
            output_field: None,
            ..binding("pick", json!({"keys": ["keep"]}))
        };
        let picked = apply_transform(&pick, &BTreeMap::new(), &input).unwrap();
        assert_eq!(picked.get("keep"), Some(&json!(1)));
        assert!(picked.get("drop").is_none());

        let rename = TransformBinding {
            operation: TransformOp::Rename,
            keys: None,
            mapping: Some(BTreeMap::from([("keep".into(), "kept".into())])),
            template: None,
            array_path: None,
            field: None,
            matcher: None,
            value: None,
            defaults: None,
            output_field: None,
            ..binding("pick", json!({"keys": ["keep"]}))
        };
        let renamed = apply_transform(&rename, &BTreeMap::new(), &input).unwrap();
        assert_eq!(renamed.get("kept"), Some(&json!(1)));

        let filter = TransformBinding {
            operation: TransformOp::FilterArray,
            keys: None,
            mapping: None,
            template: None,
            array_path: Some(vec!["items".into()]),
            field: Some("ok".into()),
            matcher: Some(FilterMatch::Equals),
            value: Some(json!(true)),
            defaults: None,
            output_field: Some("items".into()),
            ..binding("pick", json!({"keys": ["keep"]}))
        };
        let filtered = apply_transform(&filter, &BTreeMap::new(), &input).unwrap();
        assert_eq!(filtered["items"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn dates_are_formatted_moved_measured_taken_apart_and_rounded() {
        let input =
            json!({"order": {"placed": "2026-01-31T10:15:30-03:00", "paid": 1_769_951_730}});
        let date = |operation: &str, rest: Value| {
            let mut rest = rest;
            rest["value_path"] = json!(["order", "placed"]);
            rest["output_field"] = json!("out");
            run(operation, rest, input.clone()).map(|output| output["out"].clone())
        };
        assert_eq!(
            date("date_format", json!({})).unwrap(),
            json!("2026-01-31T10:15:30-03:00")
        );
        assert_eq!(
            date("date_format", json!({"format": "dd/MM/yyyy HH:mm"})).unwrap(),
            json!("31/01/2026 10:15")
        );
        // The same instant, read in another offset.
        assert_eq!(
            date(
                "date_format",
                json!({"format": "yyyy-MM-dd HH:mm ZZ", "utc_offset": "+09:00"})
            )
            .unwrap(),
            json!("2026-01-31 22:15 +09:00")
        );
        assert_eq!(
            date("date_add", json!({"amount": 1, "unit": "month"})).unwrap(),
            json!("2026-02-28T10:15:30-03:00")
        );
        assert_eq!(
            date(
                "date_add",
                json!({"amount": -36, "unit": "hours", "format": "yyyy-MM-dd"})
            )
            .unwrap(),
            json!("2026-01-29")
        );
        // `paid` is seconds since 1970: one day after `placed`.
        assert_eq!(
            date(
                "date_diff",
                json!({"other_path": ["order", "paid"], "unit": "hour"})
            )
            .unwrap(),
            json!(24)
        );
        assert_eq!(
            date("date_extract", json!({"part": "weekday"})).unwrap(),
            json!(6)
        );
        assert_eq!(
            date("date_extract", json!({"part": "week"})).unwrap(),
            json!(5)
        );
        assert_eq!(
            date("date_round", json!({"unit": "day"})).unwrap(),
            json!("2026-01-31T00:00:00-03:00")
        );
        assert_eq!(
            date("date_round", json!({"unit": "hour", "rounding": "up"})).unwrap(),
            json!("2026-01-31T11:00:00-03:00")
        );
        let now = run(
            "date_now",
            json!({"output_field": "now", "format": "yyyy"}),
            json!({}),
        )
        .unwrap();
        assert!(now["now"].as_str().unwrap().parse::<i64>().unwrap() >= 2026);
        // What is not a date fails the step; it is not written as null.
        for bad in [
            json!({"order": {"placed": "soon"}}),
            json!({"order": {}}),
            json!({"order": {"placed": true}}),
        ] {
            let binding = json!({"value_path": ["order", "placed"], "output_field": "out"});
            assert!(run("date_format", binding, bad).is_err());
        }
        assert!(date("date_add", json!({"amount": 9_000, "unit": "year"})).is_err());
    }

    #[test]
    fn hashes_and_encodings_are_written_as_text() {
        let input = json!({"body": "abc", "row": {"b": 1, "a": [true, null]}, "token": "Zm9vYmFy"});
        let value = |operation: &str, path: Value, rest: Value| {
            let mut rest = rest;
            rest["value_path"] = path;
            rest["output_field"] = json!("out");
            run(operation, rest, input.clone()).map(|output| output["out"].clone())
        };
        assert_eq!(
            value("hash", json!(["body"]), json!({})).unwrap(),
            json!("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        assert_eq!(
            value(
                "hash",
                json!(["body"]),
                json!({"algorithm": "sha256", "encoding": "base64"})
            )
            .unwrap(),
            json!("ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=")
        );
        // Something that is not text is hashed as its compact JSON, keys in order.
        let row = HashAlgorithm::Sha512.digest(br#"{"a":[true,null],"b":1}"#);
        assert_eq!(
            value("hash", json!(["row"]), json!({"algorithm": "sha512"})).unwrap(),
            json!(crate::transform_codec::hex_encode(&row))
        );
        // A keyed hash names the variable that holds the key; PATH is set wherever tests run.
        let key = std::env::var("PATH").unwrap();
        let keyed = HashAlgorithm::Sha256.hmac(key.as_bytes(), b"abc");
        assert_eq!(
            value("hash", json!(["body"]), json!({"key_env": "PATH"})).unwrap(),
            json!(crate::transform_codec::hex_encode(&keyed))
        );
        assert!(
            value(
                "hash",
                json!(["body"]),
                json!({"key_env": "REDDINGTON_NO_SUCH_KEY_59"})
            )
            .is_err()
        );
        assert!(value("hash", json!(["missing"]), json!({})).is_err());

        assert_eq!(
            value(
                "encode",
                json!(["token"]),
                json!({"codec": "base64_decode"})
            )
            .unwrap(),
            json!("foobar")
        );
        assert_eq!(
            value("encode", json!(["body"]), json!({"codec": "hex_encode"})).unwrap(),
            json!("616263")
        );
        // Text only, and only text that decodes.
        assert!(value("encode", json!(["row"]), json!({"codec": "base64_encode"})).is_err());
        assert!(value("encode", json!(["body"]), json!({"codec": "hex_decode"})).is_err());

        let first = run("uuid", json!({"output_field": "id"}), json!({})).unwrap();
        let second = run("uuid", json!({"output_field": "id"}), json!({})).unwrap();
        assert_eq!(first["id"].as_str().unwrap().len(), 36);
        assert_ne!(first["id"], second["id"]);
    }

    #[test]
    fn two_lists_are_joined_by_their_keys() {
        let input = json!({
            "orders": [
                {"id": 1, "customer": "ana", "total": 30},
                {"id": 2, "customer": "bo", "total": 5},
                {"id": 3, "customer": "cy", "total": 9},
                {"id": 4, "total": 1},
                "loose"
            ],
            "customers": [
                {"customer": "ana", "city": "Recife", "total": "kept from the second"},
                {"customer": "bo", "city": "Lisboa"},
                {"customer": "bo", "city": "Porto"},
                {"customer": "di", "city": "Faro"},
                {"customer": null, "city": "nowhere"}
            ]
        });
        let merge = |mode: &str| {
            let rest = json!({"array_path": ["orders"], "other_path": ["customers"], "mode": mode,
                              "keys": ["customer"], "output_field": "out"});
            run("merge_lists", rest, input.clone()).unwrap()
        };
        let ids = |rows: &Value| -> Vec<Value> {
            rows.as_array()
                .unwrap()
                .iter()
                .map(|row| row.get("id").cloned().unwrap_or(Value::Null))
                .collect()
        };

        let combined = merge("combine");
        assert_eq!(ids(&combined["out"]), [json!(1), json!(2), json!(2)]);
        // Where both have a field, the second list's value is kept.
        assert_eq!(
            combined["out"][0],
            json!({"id": 1, "customer": "ana", "city": "Recife", "total": "kept from the second"})
        );
        assert_eq!(combined["out"][2]["city"], json!("Porto"));
        assert_eq!(
            combined["transform_count"],
            json!({"in": 5, "other": 5, "out": 3})
        );

        let enriched = merge("enrich");
        assert_eq!(
            ids(&enriched["out"]),
            [
                json!(1),
                json!(2),
                json!(2),
                json!(3),
                json!(4),
                Value::Null
            ]
        );
        assert_eq!(
            enriched["out"][3],
            json!({"id": 3, "customer": "cy", "total": 9})
        );
        assert_eq!(enriched["out"][5], json!("loose"));

        assert_eq!(ids(&merge("keep_matches")["out"]), [json!(1), json!(2)]);
        // A row without the key, and a row that is not an object, match nothing.
        assert_eq!(
            ids(&merge("keep_non_matches")["out"]),
            [json!(3), json!(4), Value::Null]
        );
        assert_eq!(
            merge("keep_matches")["out"][0],
            json!({"id": 1, "customer": "ana", "total": 30})
        );

        let appended = run(
            "merge_lists",
            json!({"array_path": ["orders"], "other_path": ["customers"], "mode": "append"}),
            input.clone(),
        )
        .unwrap();
        // Without an output field the result takes the first list's place.
        assert_eq!(appended["orders"].as_array().unwrap().len(), 10);
        assert_eq!(appended["transform_count"]["out"], json!(10));

        // Not a list on either side fails the step.
        for (first, second) in [("orders", "missing"), ("missing", "customers")] {
            let rest = json!({"array_path": [first], "other_path": [second], "mode": "append"});
            assert!(run("merge_lists", rest, input.clone()).is_err());
        }
        // Many-to-many matches stop before they outgrow a step.
        let many: Vec<Value> = (0..150).map(|_| json!({"k": 1})).collect();
        let rest = json!({"array_path": ["a"], "other_path": ["b"], "mode": "combine", "keys": ["k"], "output_field": "out"});
        assert!(run("merge_lists", rest, json!({"a": many.clone(), "b": many})).is_err());
    }

    #[test]
    fn merge_lists_enforces_row_and_byte_limits_before_retaining_results() {
        let binding = |mode| {
            serde_json::from_value::<TransformBinding>(json!({
                "operation": "merge_lists", "mode": mode, "array_path": ["a"],
                "other_path": ["b"], "keys": ["k"]
            }))
            .unwrap()
        };
        let max = MAX_LIMIT as usize;
        let rows = vec![json!(0); max];
        assert_eq!(
            merge_lists(&binding("append"), &rows, &[]).unwrap().len(),
            max
        );
        assert_eq!(
            merge_lists(&binding("append"), &[], &rows).unwrap().len(),
            max
        );
        for first in [&rows[..], &[][..]] {
            let second = vec![json!(1); max + 1 - first.len()];
            let error = merge_lists(&binding("append"), first, &second).unwrap_err();
            assert!(error.to_string().contains("more than 10000 rows"));
        }
        let long = json!({"k": 1, "text": "x".repeat(40_000)});
        let error = merge_lists(
            &binding("combine"),
            &[long],
            &[json!({"k": 1}), json!({"k": 1})],
        )
        .unwrap_err();
        assert!(error.to_string().contains("joined rows exceed"));
    }

    #[test]
    fn indexed_merge_keeps_composite_key_types_and_partner_order() {
        let result = run(
            "merge_lists",
            json!({"array_path":["first"],"other_path":["second"],"mode":"combine",
                   "keys":["number","group"],"output_field":"out"}),
            json!({
                "first": [{"number":1,"group":["a"],"label":"first"},
                          {"number":1,"group":["b"],"label":"second"}],
                "second": [{"number":1.0,"group":["a"],"order":0},
                           {"number":1,"group":["b"],"order":1},
                           {"number":1,"group":["a"],"order":2},
                           {"number":1,"group":["a"],"order":3}]
            }),
        )
        .unwrap();
        let rows = result["out"].as_array().unwrap();
        assert_eq!(
            rows.iter()
                .map(|row| row["order"].as_i64().unwrap())
                .collect::<Vec<_>>(),
            [2, 3, 1]
        );
    }

    #[test]
    fn two_lists_are_compared_row_by_row() {
        let input = json!({
            "before": [{"sku": "a", "price": 1}, {"sku": "b", "price": 2}, {"sku": "c", "price": 3}, {"note": "no sku"}],
            "after": [{"sku": "b", "price": 2}, {"sku": "c", "price": 4}, {"sku": "d", "price": 5}, {"sku": null}]
        });
        let rest = json!({"array_path": ["before"], "other_path": ["after"], "keys": ["sku"], "output_field": "changes"});
        let output = run("compare_lists", rest, input).unwrap();
        assert_eq!(
            output["changes"],
            json!({
                "only_in_first": [{"sku": "a", "price": 1}, {"note": "no sku"}],
                "only_in_second": [{"sku": "d", "price": 5}, {"sku": null}],
                "same": [{"sku": "b", "price": 2}],
                "different": [{"first": {"sku": "c", "price": 3}, "second": {"sku": "c", "price": 4}}]
            })
        );
        assert_eq!(
            output["transform_count"],
            json!({"in": 4, "other": 4, "only_in_first": 2, "only_in_second": 2, "same": 1, "different": 1})
        );
        // The lists themselves are left as they were.
        assert_eq!(output["before"].as_array().unwrap().len(), 4);
    }

    #[test]
    fn the_newer_operations_say_what_they_need() {
        let refused = |operation: &str, rest: Value| {
            let mut document = rest.as_object().cloned().unwrap_or_default();
            document.insert("operation".into(), json!(operation));
            match serde_json::from_value::<TransformBinding>(Value::Object(document)) {
                Ok(binding) => binding.validate().is_err(),
                Err(_) => true,
            }
        };
        let value = json!({"value_path": ["at"], "output_field": "out"});
        let with = |extra: Value| {
            let mut merged = value.clone();
            for (key, item) in extra.as_object().unwrap() {
                merged[key] = item.clone();
            }
            merged
        };
        assert!(!refused("date_format", value.clone()));
        assert!(refused("date_format", json!({"output_field": "out"})));
        assert!(refused("date_format", json!({"value_path": ["at"]})));
        assert!(refused("date_format", with(json!({"format": ""}))));
        assert!(refused(
            "date_format",
            with(json!({"format": "y".repeat(65)}))
        ));
        assert!(refused(
            "date_format",
            with(json!({"utc_offset": "Nowhere/Missing"}))
        ));
        assert!(refused("date_add", value.clone()));
        assert!(refused("date_add", with(json!({"amount": 1}))));
        assert!(refused(
            "date_add",
            with(json!({"amount": 1.5, "unit": "day"}))
        ));
        assert!(refused(
            "date_add",
            with(json!({"amount": 1, "unit": "fortnight"}))
        ));
        assert!(!refused(
            "date_add",
            with(json!({"amount": 1, "unit": "days"}))
        ));
        assert!(refused("date_diff", with(json!({"unit": "day"}))));
        assert!(refused("date_extract", value.clone()));
        assert!(refused("date_extract", with(json!({"part": "era"}))));
        assert!(refused("date_round", value.clone()));
        assert!(refused(
            "date_round",
            with(json!({"unit": "day", "rounding": "sideways"}))
        ));
        assert!(!refused("date_now", json!({"output_field": "now"})));
        assert!(refused("date_now", json!({})));
        assert!(!refused("hash", value.clone()));
        assert!(refused("hash", with(json!({"algorithm": "md5"}))));
        assert!(refused("hash", with(json!({"key_env": "not a name"}))));
        assert!(refused(
            "hash",
            with(json!({"key": "a literal key is not a field"}))
        ));
        assert!(refused("encode", value.clone()));
        assert!(refused("encode", with(json!({"codec": "rot13"}))));
        assert!(!refused("uuid", json!({"output_field": "id"})));
        assert!(refused("uuid", json!({"output_field": "not a name"})));
        let lists = json!({"array_path": ["a"], "other_path": ["b"]});
        let lists_with = |extra: Value| {
            let mut merged = lists.clone();
            for (key, item) in extra.as_object().unwrap() {
                merged[key] = item.clone();
            }
            merged
        };
        assert!(refused("merge_lists", lists.clone()));
        assert!(!refused(
            "merge_lists",
            lists_with(json!({"mode": "append"}))
        ));
        assert!(refused(
            "merge_lists",
            lists_with(json!({"mode": "combine"}))
        ));
        assert!(refused(
            "merge_lists",
            lists_with(json!({"mode": "combine", "keys": []}))
        ));
        assert!(!refused(
            "merge_lists",
            lists_with(json!({"mode": "combine", "keys": ["id"]}))
        ));
        assert!(refused(
            "merge_lists",
            json!({"array_path": ["a"], "mode": "append"})
        ));
        assert!(refused(
            "merge_lists",
            lists_with(json!({"mode": "append", "output_field": "not a name"}))
        ));
        assert!(refused(
            "compare_lists",
            lists_with(json!({"keys": ["id"]}))
        ));
        assert!(!refused(
            "compare_lists",
            lists_with(json!({"keys": ["id"], "output_field": "changes"}))
        ));
        assert!(refused(
            "compare_lists",
            lists_with(json!({"output_field": "changes"}))
        ));

        for operation in [
            "date_now",
            "date_format",
            "date_add",
            "date_diff",
            "date_extract",
            "date_round",
            "hash",
            "encode",
            "uuid",
            "merge_lists",
            "compare_lists",
        ] {
            let op: TransformOp = serde_json::from_value(json!(operation)).unwrap();
            assert_eq!(op.min_schema(), VALUE_VERSION, "{operation}");
            assert_eq!(op.as_str(), operation);
        }
        // The older operations keep the schema they had.
        let sort: TransformOp = serde_json::from_value(json!("sort")).unwrap();
        assert_eq!(
            (sort.min_schema(), TransformOp::Pick.min_schema()),
            (LIST_VERSION, IR_VERSION)
        );
    }

    #[test]
    fn stop_error_writes_its_message_and_respond_writes_a_response() {
        let input =
            json!({"order": {"id": "A-17", "total": 0, "url": "https://example.com/o/A-17"}});
        let stopped = run(
            "stop_error",
            json!({"template": "  order {{input.order.id}} has no total  "}),
            input.clone(),
        )
        .unwrap();
        assert_eq!(stopped[STOP_KEY], json!("order A-17 has no total"));
        // A message that renders to nothing is a mistake in the workflow.
        assert!(
            run(
                "stop_error",
                json!({"template": "{{input.missing}}"}),
                input.clone()
            )
            .is_err()
        );

        let respond = |rest: Value| {
            run("respond", rest, input.clone()).map(|output| output[RESPONSE_KEY].clone())
        };
        assert_eq!(
            respond(json!({})).unwrap(),
            json!({"status": 200, "content_type": "json", "headers": {}})
        );
        assert_eq!(
            respond(json!({"status_code": 201, "value_path": ["order"]})).unwrap(),
            json!({"status": 201, "content_type": "json", "headers": {}, "body": input["order"]})
        );
        // A body from a template is text unless the step says otherwise.
        assert_eq!(
            respond(json!({"template": "order {{input.order.id}} received"})).unwrap(),
            json!({"status": 200, "content_type": "text", "headers": {}, "body": "order A-17 received"})
        );
        assert_eq!(
            respond(json!({"template": "<h1>{{input.order.id}}</h1>", "content_type": "html"}))
                .unwrap()["content_type"],
            json!("html")
        );
        assert_eq!(
            respond(json!({"status_code": 303, "headers": {"Location": "{{input.order.url}}"}}))
                .unwrap(),
            json!({"status": 303, "content_type": "json", "headers": {"Location": "https://example.com/o/A-17"}})
        );
        // The rest of the payload goes on to the next step.
        let passed = run(
            "respond",
            json!({"value_path": ["order", "id"]}),
            input.clone(),
        )
        .unwrap();
        assert_eq!(passed["order"], input["order"]);
        assert!(respond(json!({"value_path": ["missing"]})).is_err());
        assert!(respond(json!({"headers": {"Location": "{{input.order.id}}"}})).is_err());
    }

    #[test]
    fn the_flow_operations_say_what_they_need() {
        let refused = |operation: &str, rest: Value| {
            let mut document = rest.as_object().cloned().unwrap_or_default();
            document.insert("operation".into(), json!(operation));
            match serde_json::from_value::<TransformBinding>(Value::Object(document)) {
                Ok(binding) => binding.validate().is_err(),
                Err(_) => true,
            }
        };
        assert!(!refused("stop_error", json!({"template": "stop"})));
        assert!(refused("stop_error", json!({})));
        assert!(refused("stop_error", json!({"template": ""})));
        assert!(refused("stop_error", json!({"template": "x".repeat(501)})));
        let key = format!("sk-{}", "a1B2".repeat(6));
        assert!(refused(
            "stop_error",
            json!({ "template": format!("key {key}") })
        ));

        assert!(!refused("respond", json!({})));
        assert!(!refused("respond", json!({"status_code": 599})));
        assert!(refused("respond", json!({"status_code": 199})));
        assert!(refused("respond", json!({"status_code": 600})));
        assert!(refused("respond", json!({"status_code": "200"})));
        assert!(refused(
            "respond",
            json!({"template": "a", "value_path": ["b"]})
        ));
        assert!(refused("respond", json!({"template": ""})));
        assert!(refused("respond", json!({ "template": key })));
        assert!(refused("respond", json!({"value_path": []})));
        assert!(refused("respond", json!({"content_type": "xml"})));
        assert!(refused(
            "respond",
            json!({"headers": {"Set-Cookie": "a=b"}})
        ));
        assert!(refused(
            "respond",
            json!({"headers": {"Content-Type": "text/html"}})
        ));
        assert!(!refused(
            "respond",
            json!({"headers": {"X-Request-Id": "{{input.id}}"}})
        ));

        for operation in ["stop_error", "respond"] {
            let op: TransformOp = serde_json::from_value(json!(operation)).unwrap();
            assert_eq!(op.min_schema(), FLOW_VERSION, "{operation}");
            assert_eq!(op.as_str(), operation);
        }
        // Three schemas came after the flow operations: the webhook options',
        // the deactivated nodes' and the condition tests', the newest the
        // runtime reads.
        assert_eq!(FLOW_VERSION + 1, crate::webhook_options::IR_VERSION);
        assert_eq!(FLOW_VERSION + 2, crate::workflow_disabled::IR_VERSION);
        assert_eq!(FLOW_VERSION + 3, crate::workflow_conditions::TESTS_VERSION);
        assert_eq!(
            crate::workflow_conditions::TESTS_VERSION,
            crate::model::MAX_SCHEMA
        );
        assert_eq!(TransformOp::Hash.min_schema(), VALUE_VERSION);
    }

    #[test]
    fn a_date_operation_in_a_time_zone_follows_that_zones_clock() {
        let on = |operation: &str, placed: &str, rest: Value| {
            let mut rest = rest;
            rest["value_path"] = json!(["at"]);
            rest["output_field"] = json!("out");
            run(operation, rest, json!({ "at": placed })).map(|output| output["out"].clone())
        };
        let new_york = |rest: Value| {
            let mut rest = rest;
            rest["utc_offset"] = json!("America/New_York");
            rest
        };
        // One instant in winter and one in summer take the offset of their day.
        assert_eq!(
            on("date_format", "2027-01-15T12:00:00Z", new_york(json!({}))).unwrap(),
            json!("2027-01-15T07:00:00-05:00")
        );
        assert_eq!(
            on("date_format", "2027-07-15T12:00:00Z", new_york(json!({}))).unwrap(),
            json!("2027-07-15T08:00:00-04:00")
        );
        assert_eq!(
            on(
                "date_extract",
                "2027-07-15T03:30:00Z",
                new_york(json!({"part": "day"}))
            )
            .unwrap(),
            json!(14)
        );
        // A day keeps the time of day across the change of 14 March 2027;
        // 24 hours are 24 hours.
        let eve = "2027-03-13T09:00:00-05:00";
        assert_eq!(
            on(
                "date_add",
                eve,
                new_york(json!({"amount": 1, "unit": "day"}))
            )
            .unwrap(),
            json!("2027-03-14T09:00:00-04:00")
        );
        assert_eq!(
            on(
                "date_add",
                eve,
                new_york(json!({"amount": 24, "unit": "hour"}))
            )
            .unwrap(),
            json!("2027-03-14T10:00:00-04:00")
        );
        assert_eq!(
            on(
                "date_add",
                eve,
                new_york(json!({"amount": 8, "unit": "month"}))
            )
            .unwrap(),
            json!("2027-11-13T09:00:00-05:00")
        );
        // A time the clock skips moves ahead by the skip.
        assert_eq!(
            on(
                "date_add",
                "2027-03-13T02:30:00-05:00",
                new_york(json!({"amount": 1, "unit": "day"}))
            )
            .unwrap(),
            json!("2027-03-14T03:30:00-04:00")
        );
        // A time the clock shows twice: reached from before, the first one.
        assert_eq!(
            on(
                "date_add",
                "2027-11-06T01:30:00-04:00",
                new_york(json!({"amount": 1, "unit": "day"}))
            )
            .unwrap(),
            json!("2027-11-07T01:30:00-04:00")
        );
        // The start of a day and of a month are the zone's.
        assert_eq!(
            on(
                "date_round",
                "2027-03-14T15:00:00Z",
                new_york(json!({"unit": "day"}))
            )
            .unwrap(),
            json!("2027-03-14T00:00:00-05:00")
        );
        assert_eq!(
            on(
                "date_round",
                "2027-03-20T15:00:00Z",
                new_york(json!({"unit": "month", "rounding": "up"}))
            )
            .unwrap(),
            json!("2027-04-01T00:00:00-04:00")
        );
        // A fixed offset reads as it always did, and a zone the system does
        // not have is refused with the reason.
        assert_eq!(
            on(
                "date_add",
                eve,
                json!({"amount": 1, "unit": "day", "utc_offset": "-05:00"})
            )
            .unwrap(),
            json!("2027-03-14T09:00:00-05:00")
        );
        let refused = on("date_format", eve, json!({"utc_offset": "Nowhere/Missing"}))
            .unwrap_err()
            .to_string();
        assert!(refused.contains("time zone database"), "{refused}");
        let refused = on("date_format", eve, json!({"utc_offset": "../etc/passwd"}))
            .unwrap_err()
            .to_string();
        assert!(refused.contains("is not a zone name"), "{refused}");
    }

    #[test]
    fn respond_sent_as_a_file_names_a_file_of_the_vault() {
        let input = json!({"report": {"file_id": "file-9f2c"}, "n": "9f2c"});
        let respond = |rest: Value| {
            run("respond", rest, input.clone()).map(|output| output[RESPONSE_KEY].clone())
        };
        assert_eq!(
            respond(json!({"content_type": "file", "file_id": "file-9f2c"})).unwrap(),
            json!({"status": 200, "content_type": "file", "headers": {},
                   "file": {"id": "file-9f2c", "inline": false}})
        );
        assert_eq!(
            respond(
                json!({"content_type": "file", "file_id": "abc", "file_inline": true,
                           "status_code": 201, "headers": {"X-A": "b"}})
            )
            .unwrap(),
            json!({"status": 201, "content_type": "file", "headers": {"X-A": "b"},
                   "file": {"id": "abc", "inline": true}})
        );
        // A placeholder is never filled in, also when it would give an id: a
        // document that was stored some other way is refused by the step too.
        for written in [
            "{{input.report.file_id}}",
            "file-{{input.n}}",
            "{{input.missing}}",
            " file-9f2c ",
        ] {
            let refused = respond(json!({"content_type": "file", "file_id": written})).unwrap_err();
            assert!(
                matches!(&refused, Error::Invalid(said) if said == RESPOND_FILE_ID),
                "{written}: {refused:?}"
            );
        }
    }

    #[test]
    fn only_a_respond_step_sent_as_a_file_allows_a_file() {
        let allows = |operation: &str, rest: Value| {
            binding(operation, rest).reply_file_id().map(str::to_owned)
        };
        assert_eq!(
            allows("respond", json!({"content_type": "file", "file_id": "abc"})).as_deref(),
            Some("abc")
        );
        for (operation, rest) in [
            ("respond", json!({"content_type": "file"})),
            ("respond", json!({"content_type": "json", "file_id": "abc"})),
            ("respond", json!({"file_id": "abc"})),
            ("uuid", json!({"content_type": "file", "file_id": "abc"})),
        ] {
            assert_eq!(allows(operation, rest.clone()), None, "{operation} {rest}");
        }
    }

    #[test]
    fn the_file_fields_are_checked_when_the_workflow_is_saved() {
        let said = |operation: &str, rest: Value| -> Option<String> {
            match binding(operation, rest).validate() {
                Err(Error::Invalid(said)) => Some(said),
                Err(other) => Some(other.to_string()),
                Ok(()) => None,
            }
        };
        let file = |rest: Value| {
            let mut document = rest.as_object().cloned().unwrap_or_default();
            document.insert("content_type".into(), json!("file"));
            said("respond", Value::Object(document))
        };
        assert_eq!(file(json!({"file_id": "abc"})), None);
        assert_eq!(file(json!({"file_id": "abc", "file_inline": true})), None);
        assert_eq!(
            file(json!({"file_id": "abc", "status_code": 201, "headers": {"X-A": "b"}})),
            None
        );
        // It needs its file.
        for rest in [
            json!({}),
            json!({"file_id": ""}),
            json!({"file_id": "a\nb"}),
            json!({"file_id": " abc"}),
            // The saved workflow names the file: nothing fills the id in.
            json!({"file_id": "{{input.file_id}}"}),
            json!({"file_id": "file-{{input.n}}"}),
            json!({"file_id": "{{vars.report}}"}),
            json!({"file_inline": true}),
        ] {
            assert_eq!(
                file(rest.clone()).as_deref(),
                Some(RESPOND_FILE_ID),
                "{rest}"
            );
        }
        assert_eq!(
            file(json!({ "file_id": "x".repeat(65) })).as_deref(),
            Some(RESPOND_FILE_ID)
        );
        let key = format!("sk-{}", "a".repeat(40));
        assert_eq!(
            file(json!({ "file_id": key })).as_deref(),
            Some(RESPOND_FILE_ID)
        );
        // The file is the whole answer.
        for rest in [
            json!({"file_id": "abc", "template": "hello"}),
            json!({"file_id": "abc", "value_path": ["order"]}),
        ] {
            assert_eq!(
                file(rest.clone()).as_deref(),
                Some(RESPOND_FILE_ALONE),
                "{rest}"
            );
        }
        // The two fields belong to that step and to no other.
        for (operation, rest) in [
            ("respond", json!({"file_id": "abc"})),
            ("respond", json!({"file_inline": false})),
            ("respond", json!({"content_type": "json", "file_id": "abc"})),
            (
                "respond",
                json!({"content_type": "html", "template": "<p>x</p>", "file_inline": true}),
            ),
            ("stop_error", json!({"template": "stop", "file_id": "abc"})),
            ("pick", json!({"keys": ["a"], "file_id": "abc"})),
            ("uuid", json!({"file_inline": true})),
        ] {
            assert_eq!(
                said(operation, rest.clone()).as_deref(),
                Some(FILE_FIELDS_ELSEWHERE),
                "{operation} {rest}"
            );
        }
        // Not a text and not a yes or no: not read at all.
        for rest in [
            json!({"content_type": "file", "file_id": 7}),
            json!({"content_type": "file", "file_id": "abc", "file_inline": "yes"}),
        ] {
            let mut document = rest.as_object().cloned().unwrap();
            document.insert("operation".into(), json!("respond"));
            assert!(
                serde_json::from_value::<TransformBinding>(Value::Object(document)).is_err(),
                "{rest}"
            );
        }
        // A step that names none is written as it was before.
        let plain = serde_json::to_value(binding("respond", json!({"status_code": 201}))).unwrap();
        assert_eq!(plain, json!({"operation": "respond", "status_code": 201}));
    }
}
