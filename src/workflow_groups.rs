//! Schema-26 N8N-style canvas group frames.
use crate::model::{Error, Result, Workflow, valid_id, valid_text};
use crate::model_providers::contains_secret_material;
use serde::{Deserialize, Serialize};

pub const IR_VERSION: u32 = 26;
pub const MAX_GROUPS: usize = 40;
const MAX_TITLE: usize = 120;
const MAX_DESCRIPTION: usize = 280;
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
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub collapsed: bool,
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
        if !self.description.is_empty()
            && (!valid_text(&self.description, MAX_DESCRIPTION, false)
                || contains_secret_material(&self.description))
        {
            return Err(Error::Invalid("invalid canvas group description".into()));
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn moving_multiple_nodes_uses_existing_position_fields() {
        let original = json!({
            "schema_version": 3,
            "id": "move",
            "name": "Move",
            "nodes": [
                {"id": "start", "kind": "manual", "position": {"x": 80, "y": 160}},
                {"id": "alpha", "kind": "set", "fields": {"a": 1}, "position": {"x": 360, "y": 160}},
                {"id": "beta", "kind": "set", "fields": {"b": 2}, "position": {"x": 640, "y": 160}}
            ],
            "edges": [
                {"from": "start", "from_port": "main", "to": "alpha"},
                {"from": "alpha", "from_port": "main", "to": "beta"}
            ]
        });
        let mut moved = original.clone();
        moved["nodes"][1]["position"] = json!({"x": 408, "y": 192});
        moved["nodes"][2]["position"] = json!({"x": 688, "y": 192});
        let workflow: Workflow = serde_json::from_value(moved).unwrap();
        workflow.validate_manual().unwrap();
        let saved = serde_json::to_value(workflow).unwrap();
        assert_eq!(saved["schema_version"], 3);
        assert_eq!(
            saved["nodes"][0]["position"],
            original["nodes"][0]["position"]
        );
        assert_eq!(saved["nodes"][1]["position"], json!({"x": 408, "y": 192}));
        assert_eq!(saved["nodes"][2]["position"], json!({"x": 688, "y": 192}));
        assert_eq!(saved["edges"][0]["from"], "start");
        assert_eq!(saved["edges"][0]["to"], "alpha");
        assert_eq!(saved["edges"][1]["from"], "alpha");
        assert_eq!(saved["edges"][1]["to"], "beta");
    }
}
