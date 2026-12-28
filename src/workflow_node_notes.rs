//! A note on a node: what the node is for, written by whoever built the
//! workflow. It is kept with the node, shown in its editor and, when asked,
//! under its name on the canvas. A run does not read it.
use crate::model::{Error, Node, Result};
use crate::model_providers::contains_secret_material;

/// The workflow schema from which a node may carry a note (the one that
/// introduced `disabled`, the other option that only describes a node).
pub const IR_VERSION: u32 = 31;
pub const MAX_NOTE_CHARS: usize = 2_000;

pub fn validate_node(node: &Node, schema_version: u32) -> Result<()> {
    let Some(note) = node.notes.as_deref() else {
        if node.notes_in_flow {
            return Err(Error::Invalid(format!(
                "node `{}` shows a note on the canvas and has none",
                node.id
            )));
        }
        return Ok(());
    };
    if schema_version < IR_VERSION {
        return Err(Error::Invalid(format!(
            "a note on a node requires workflow schema_version {IR_VERSION}"
        )));
    }
    if note.trim().is_empty() || note.chars().count() > MAX_NOTE_CHARS {
        return Err(Error::Invalid(format!(
            "the note of node `{}` is 1 to {MAX_NOTE_CHARS} characters",
            node.id
        )));
    }
    if note
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
    {
        return Err(Error::Invalid(format!(
            "the note of node `{}` holds a control character",
            node.id
        )));
    }
    // A note is stored with the workflow and travels with its exports.
    if contains_secret_material(note) {
        return Err(Error::Invalid(format!(
            "the note of node `{}` looks like it holds a credential: name the environment variable instead",
            node.id
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn node(extra: Value) -> Node {
        let mut value = json!({"id": "mark", "kind": "set", "fields": {"a": 1}});
        value
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn a_note_is_text_of_a_bounded_length_from_schema_31() {
        let noted = node(json!({"notes": "Marks the order as seen.\nAsk Ana before changing."}));
        assert!(validate_node(&noted, 31).is_ok());
        assert!(validate_node(&noted, 32).is_ok());
        assert!(validate_node(&noted, 30).is_err());
        // A node without a note is as it was at any schema.
        assert!(validate_node(&node(json!({})), 26).is_ok());
        let long = |count: usize| node(json!({"notes": "é".repeat(count)}));
        assert!(validate_node(&long(MAX_NOTE_CHARS), 31).is_ok());
        assert!(validate_node(&long(MAX_NOTE_CHARS + 1), 31).is_err());
        for empty in ["", " ", "\n\t "] {
            assert!(
                validate_node(&node(json!({"notes": empty})), 31).is_err(),
                "{empty:?}"
            );
        }
        assert!(validate_node(&node(json!({"notes": "bell\u{7}"})), 31).is_err());
        assert!(validate_node(&node(json!({"notes": "esc\u{1b}[0m"})), 31).is_err());
    }

    #[test]
    fn a_note_that_looks_like_a_credential_is_refused() {
        let key = format!("sk-{}", "a1b2c3d4e5f6a7b8c9d0e1f2");
        for text in [
            format!("the key is {key}"),
            "send Authorization: Basic abc".to_owned(),
            "use Bearer abc.def.ghi".to_owned(),
            "call with api_key=abc123".to_owned(),
        ] {
            assert!(
                validate_node(&node(json!({"notes": text})), 31).is_err(),
                "{text}"
            );
        }
        // Naming the variable is what a note is for.
        assert!(
            validate_node(
                &node(json!({"notes": "Reads ORDERS_API_KEY from the environment."})),
                31
            )
            .is_ok()
        );
    }

    #[test]
    fn showing_a_note_on_the_canvas_needs_a_note() {
        assert!(validate_node(&node(json!({"notes": "Why", "notes_in_flow": true})), 31).is_ok());
        assert!(validate_node(&node(json!({"notes_in_flow": true})), 31).is_err());
        // Written only when set.
        let plain = serde_json::to_value(node(json!({}))).unwrap();
        assert!(plain.get("notes").is_none() && plain.get("notes_in_flow").is_none());
        let shown =
            serde_json::to_value(node(json!({"notes": "Why", "notes_in_flow": true}))).unwrap();
        assert_eq!(shown["notes"], json!("Why"));
        assert_eq!(shown["notes_in_flow"], json!(true));
    }
}
