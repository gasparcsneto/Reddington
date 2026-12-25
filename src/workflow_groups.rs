//! Schema-26 N8N-style canvas group frames.
use crate::model::{Error, Result, Workflow, valid_id, valid_text};
use crate::model_providers::contains_secret_material;
use serde::{Deserialize, Serialize};

pub const IR_VERSION: u32 = 26;
pub const MAX_GROUPS: usize = 40;
const MAX_TITLE: usize = 120;
const MIN_WIDTH: i32 = 160;
const MIN_HEIGHT: i32 = 120;
const MAX_WIDTH: i32 = 2_400;
const MAX_HEIGHT: i32 = 1_600;
const MAX_COORD: i32 = 8_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupColor {
    #[default]
    Indigo,
    Emerald,
    Amber,
    Rose,
    Slate,
}

impl GroupColor {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Indigo => "indigo",
            Self::Emerald => "emerald",
            Self::Amber => "amber",
            Self::Rose => "rose",
            Self::Slate => "slate",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanvasGroup {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub color: GroupColor,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl CanvasGroup {
    pub fn validate(&self) -> Result<()> {
        if !valid_id(&self.id) {
            return Err(Error::Invalid("invalid canvas group id".into()));
        }
        if !valid_text(&self.title, MAX_TITLE, false) || contains_secret_material(&self.title) {
            return Err(Error::Invalid("invalid canvas group title".into()));
        }
        if self.x.abs() > MAX_COORD || self.y.abs() > MAX_COORD {
            return Err(Error::Invalid(
                "canvas group position is out of range".into(),
            ));
        }
        if !(MIN_WIDTH..=MAX_WIDTH).contains(&self.width)
            || !(MIN_HEIGHT..=MAX_HEIGHT).contains(&self.height)
        {
            return Err(Error::Invalid("canvas group size is out of range".into()));
        }
        Ok(())
    }
}

pub fn validate_workflow(workflow: &Workflow) -> Result<()> {
    if workflow.groups.is_empty() {
        return Ok(());
    }
    if workflow.schema_version < IR_VERSION {
        return Err(Error::Invalid(
            "canvas group frames require workflow schema_version 26".into(),
        ));
    }
    if workflow.groups.len() > MAX_GROUPS {
        return Err(Error::Invalid(
            "workflows support at most 40 canvas group frames".into(),
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    for group in &workflow.groups {
        group.validate()?;
        if !seen.insert(group.id.as_str()) {
            return Err(Error::Invalid("duplicate canvas group id".into()));
        }
    }
    Ok(())
}
