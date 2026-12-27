//! Attempt-local task list for the native workflow agent tool loop.
//! Completion is self-reported by the model, not an execution receipt.
use crate::model::{Error, Result, valid_id};
use crate::workspace_vars::looks_like_secret_value;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

const MAX_ITEMS: usize = 12;
const MAX_TITLE: usize = 160;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Status {
    Pending,
    InProgress,
    Completed,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Item {
    id: String,
    title: String,
    status: Status,
}

#[derive(Default)]
pub struct TodoList {
    items: Vec<Item>,
}

impl TodoList {
    pub fn read(&self) -> Value {
        json!({
            "scope": "attempt",
            "source": "agent_reported",
            "items": self.items,
        })
    }

    /// Replacement is atomic: invalid input never clears the earlier list.
    pub fn replace(&mut self, arguments: &Map<String, Value>) -> Result<Value> {
        let invalid = |reason: &str| Error::Invalid(format!("todo_write: {reason}"));
        let values = arguments
            .get("items")
            .and_then(Value::as_array)
            .filter(|items| items.len() <= MAX_ITEMS)
            .ok_or_else(|| invalid("items must be an array of at most 12 tasks"))?;
        if arguments.len() != 1 {
            return Err(invalid("only the items argument is allowed"));
        }
        let mut next = Vec::with_capacity(values.len());
        let mut seen = BTreeSet::new();
        let mut active = 0;
        for value in values {
            let item: Item = serde_json::from_value(value.clone())
                .map_err(|_| invalid("invalid task fields or status"))?;
            if !valid_id(&item.id)
                || looks_like_secret_value(&item.id)
                || !seen.insert(item.id.clone())
                || item.title.trim().is_empty()
                || item.title.len() > MAX_TITLE
                || item.title.chars().any(char::is_control)
                || looks_like_secret_value(&item.title)
            {
                return Err(invalid("invalid or duplicate task id, or invalid title"));
            }
            if item.status == Status::InProgress {
                active += 1;
                if active > 1 {
                    return Err(invalid("at most one task can be in progress"));
                }
            }
            next.push(item);
        }
        self.items = next;
        Ok(self.read())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn list_is_attempt_local_and_invalid_replacement_is_atomic() {
        let mut list = TodoList::default();
        assert_eq!(list.read()["items"], json!([]));
        let good = args(json!({"items": [
            {"id": "review", "title": "Read the report", "status": "in_progress"},
            {"id": "write", "title": "Write observations", "status": "pending"}
        ]}));
        let before = list.replace(&good).unwrap();
        assert_eq!(before["source"], "agent_reported");
        for bad in [
            json!({"items": [
                {"id": "review", "title": "one", "status": "pending"},
                {"id": "review", "title": "two", "status": "completed"}
            ]}),
            json!({"items": [
                {"id": "one", "title": "one", "status": "in_progress"},
                {"id": "two", "title": "two", "status": "in_progress"}
            ]}),
            json!({"items": [{"id": "one", "title": "invalid", "status": "done"}]}),
            json!({"items": [], "scope": "other attempt"}),
            json!({"items": [{"id": "one", "title": "x".repeat(161), "status": "pending"}]}),
            json!({"items": [{"id": "one", "title": format!("sk-{}", "aB3d".repeat(8)), "status": "pending"}]}),
        ] {
            assert!(list.replace(&args(bad)).is_err());
            assert_eq!(list.read(), before);
        }
        assert_eq!(TodoList::default().read()["items"], json!([]));
        assert_eq!(
            list.replace(&args(json!({"items": []}))).unwrap()["items"],
            json!([])
        );
    }
}
