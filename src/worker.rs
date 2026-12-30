use crate::model::{Node, NodeKind, Payload, Result, validate_payload};
use crate::ports::{ExecutionQueue, Failure, NodeExecutor};

pub struct PureExecutor;

impl NodeExecutor for PureExecutor {
    fn execute(&self, node: &Node, mut input: Payload) -> std::result::Result<Payload, Failure> {
        if crate::workflow_pin::is_pinned(node) {
            return crate::workflow_pin::pinned_payload(node).map_err(|_| Failure::InvalidOutput);
        }
        match node.kind {
            NodeKind::Manual
            | NodeKind::Condition
            | NodeKind::Wait
            | NodeKind::Join
            | NodeKind::Batch
            | NodeKind::Switch
            | NodeKind::HumanInput => {}
            NodeKind::Trigger => {
                input = crate::workflow_nodes::apply_trigger_payload(node, input, 0)
                    .map_err(|_| Failure::InvalidOutput)?;
            }
            NodeKind::Set => {
                let fields = node.fields.as_ref().ok_or(Failure::InvalidOutput)?;
                input.extend(fields.clone());
            }
            NodeKind::McpPure
            | NodeKind::Llm
            | NodeKind::Agent
            | NodeKind::Memory
            | NodeKind::Checkpoint
            | NodeKind::Subworkflow
            | NodeKind::McpTool
            | NodeKind::Compare
            | NodeKind::Http
            | NodeKind::Transform
            | NodeKind::Knowledge
            | NodeKind::Crew
            | NodeKind::Router
            | NodeKind::Code
            | NodeKind::Loop
            | NodeKind::Guardrail
            | NodeKind::Media
            | NodeKind::Notify
            | NodeKind::Cache
            | NodeKind::WebExtract
            | NodeKind::DataTable => {
                return Err(Failure::InvalidOutput);
            }
        }
        validate_payload(&input).map_err(|_| Failure::InvalidOutput)?;
        Ok(input)
    }
}

pub fn finish_claim(
    queue: &mut impl ExecutionQueue,
    executor: &impl NodeExecutor,
    claim: &crate::model::Claim,
    clock: impl Fn() -> i64,
) -> Result<()> {
    let outcome = if claim.item_mode {
        crate::workflow_items::execute(executor, &claim.node, claim.input.clone())
    } else {
        executor.execute(&claim.node, claim.input.clone())
    };
    match outcome {
        Ok(output) => queue.finish_with_clock(claim, &output, &clock)?,
        Err(failure) => queue.fail(claim, failure, clock())?,
    }
    Ok(())
}

pub fn tick(
    queue: &mut impl ExecutionQueue,
    executor: &impl NodeExecutor,
    worker: &str,
    clock: impl Fn() -> i64,
) -> Result<bool> {
    let Some(claim) = queue.claim(worker, clock())? else {
        return Ok(false);
    };
    finish_claim(queue, executor, &claim, clock)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn set_replaces_selected_fields_only() {
        let node: Node = serde_json::from_value(json!({
            "id":"step","kind":"set","fields":{"replace":5}
        }))
        .unwrap();
        let input = serde_json::from_value(json!({"keep":2,"replace":1})).unwrap();
        assert_eq!(
            PureExecutor.execute(&node, input).unwrap(),
            *json!({"keep":2,"replace":5}).as_object().unwrap()
        );
    }
}
