//! Schema-19 N8N-style canvas sticky notes.
use crate::model::{Error, Result, Workflow, valid_id, valid_text};
use crate::model_providers::contains_secret_material;
use serde::{Deserialize, Serialize};

pub const IR_VERSION: u32 = 19;
pub const MAX_ANNOTATIONS: usize = 50;
const MAX_TITLE: usize = 120;
const MAX_BODY: usize = 4_096;
const MIN_SIZE: i32 = 80;
const MAX_SIZE: i32 = 640;
const MAX_COORD: i32 = 8_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnnotationKind {
    #[default]
    Sticky,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnnotationColor {
    #[default]
    Amber,
    Blue,
    Purple,
    Emerald,
    Coral,
    Rose,
    Teal,
    Slate,
}

impl AnnotationColor {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Amber => "amber",
            Self::Blue => "blue",
            Self::Purple => "purple",
            Self::Emerald => "emerald",
            Self::Coral => "coral",
            Self::Rose => "rose",
            Self::Teal => "teal",
            Self::Slate => "slate",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnnotationFormat {
    #[default]
    Plain,
    Markdown,
}

impl AnnotationFormat {
    fn is_plain(&self) -> bool {
        *self == Self::Plain
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Annotation {
    pub id: String,
    #[serde(default)]
    pub kind: AnnotationKind,
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default, skip_serializing_if = "AnnotationFormat::is_plain")]
    pub format: AnnotationFormat,
    #[serde(default)]
    pub color: AnnotationColor,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Annotation {
    pub fn validate(&self) -> Result<()> {
        if !valid_id(&self.id) {
            return Err(Error::Invalid("invalid annotation id".into()));
        }
        if self.kind != AnnotationKind::Sticky {
            return Err(Error::Invalid(
                "annotations currently support sticky notes".into(),
            ));
        }
        if !valid_text(&self.title, MAX_TITLE, false) || contains_secret_material(&self.title) {
            return Err(Error::Invalid("invalid sticky note title".into()));
        }
        if self.body.len() > MAX_BODY
            || self
                .body
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
            || contains_secret_material(&self.body)
        {
            return Err(Error::Invalid("invalid sticky note body".into()));
        }
        if self.x.abs() > MAX_COORD || self.y.abs() > MAX_COORD {
            return Err(Error::Invalid(
                "sticky note position is out of range".into(),
            ));
        }
        if !(MIN_SIZE..=MAX_SIZE).contains(&self.width)
            || !(MIN_SIZE..=MAX_SIZE).contains(&self.height)
        {
            return Err(Error::Invalid(
                "sticky note size must be between 80 and 640".into(),
            ));
        }
        Ok(())
    }
}

pub fn validate_workflow(workflow: &Workflow) -> Result<()> {
    if workflow.annotations.is_empty() {
        return Ok(());
    }
    if workflow.schema_version < IR_VERSION {
        return Err(Error::Invalid(
            "canvas annotations require workflow schema_version 19".into(),
        ));
    }
    if workflow.annotations.len() > MAX_ANNOTATIONS {
        return Err(Error::Invalid(
            "workflows support at most 50 sticky notes".into(),
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    for annotation in &workflow.annotations {
        annotation.validate()?;
        if !seen.insert(annotation.id.as_str()) {
            return Err(Error::Invalid("duplicate annotation id".into()));
        }
    }
    Ok(())
}
