//! Bounded, data-only JMESPath for an already selected JSON value.

use jmespath::{
    Runtime,
    ast::{Ast, Comparator},
};
use serde::Serialize;
use serde_json::Value;
use std::io::{self, Write};

const MAX_QUERY_BYTES: usize = 256;
const MAX_SYNTAX_BYTES: usize = 64;
const MAX_JSON_BYTES: usize = 16 * 1024;
const MAX_INPUT_NODES: usize = 512;
const MAX_INPUT_DEPTH: usize = 8;
const MAX_WIDTH: usize = 64;
const MAX_SELECTIONS: usize = 8;
const MAX_AST_DEPTH: usize = 16;
const MAX_AST_WORK: usize = 8192;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum QueryError {
    QueryLimit,
    InputLimit,
    OutputLimit,
    Syntax,
    Unsupported,
    SensitiveData,
    Evaluation,
}

struct Policy<'a> {
    blocked_field: &'a dyn Fn(&str) -> bool,
    blocked_text: &'a dyn Fn(&str) -> bool,
}

impl Policy<'_> {
    fn field(&self, field: &str) -> Result<(), QueryError> {
        if (self.blocked_field)(field) {
            return Err(QueryError::SensitiveData);
        }
        self.text(field)
    }

    fn text(&self, text: &str) -> Result<(), QueryError> {
        if (self.blocked_text)(text) {
            return Err(QueryError::SensitiveData);
        }
        Ok(())
    }
}

struct InputBudget {
    nodes: usize,
    text_bytes: usize,
}

impl InputBudget {
    fn take_text(&mut self, text: &str) -> Result<(), QueryError> {
        self.text_bytes = self
            .text_bytes
            .checked_sub(text.len())
            .ok_or(QueryError::InputLimit)?;
        Ok(())
    }

    fn inspect(
        &mut self,
        input: &Value,
        depth: usize,
        policy: &Policy<'_>,
    ) -> Result<(), QueryError> {
        if depth > MAX_INPUT_DEPTH || self.nodes == 0 {
            return Err(QueryError::InputLimit);
        }
        self.nodes -= 1;
        match input {
            Value::Array(items) => {
                if items.len() > MAX_WIDTH {
                    return Err(QueryError::InputLimit);
                }
                for item in items {
                    self.inspect(item, depth + 1, policy)?;
                }
            }
            Value::Object(fields) => {
                if fields.len() > MAX_WIDTH {
                    return Err(QueryError::InputLimit);
                }
                for (field, value) in fields {
                    self.take_text(field)?;
                    policy.field(field)?;
                    self.inspect(value, depth + 1, policy)?;
                }
            }
            Value::String(text) => {
                self.take_text(text)?;
                policy.text(text)?;
            }
            _ => {}
        }
        Ok(())
    }
}

struct ByteLimit(usize);

impl Write for ByteLimit {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .checked_sub(bytes.len())
            .ok_or_else(|| io::Error::other("JMESPath JSON byte limit"))?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn check_json_size<T: Serialize>(value: &T, limit: QueryError) -> Result<(), QueryError> {
    serde_json::to_writer(ByteLimit(MAX_JSON_BYTES), value).map_err(|_| limit)
}

fn is_literal(node: &Ast) -> bool {
    matches!(node, Ast::Literal { value, .. }
        if value.is_null() || value.is_boolean() || value.is_number() || value.is_string())
}

fn exact_comparison_literal(node: &Ast) -> bool {
    matches!(node, Ast::Literal { value, .. }
        if value.is_null() || value.is_boolean() || value.is_string())
}

fn ast_work(node: &Ast, depth: usize, policy: &Policy<'_>) -> Result<usize, QueryError> {
    if depth > MAX_AST_DEPTH {
        return Err(QueryError::QueryLimit);
    }
    let child = |node| ast_work(node, depth + 1, policy);
    let work = 1 + match node {
        Ast::Field { name, .. } => {
            policy.field(name)?;
            0
        }
        Ast::Identity { .. } => 0,
        Ast::Index { idx, .. } if (-64..=64).contains(idx) => 0,
        Ast::Literal { value, .. } if is_literal(node) => {
            if let Some(text) = value.as_string() {
                policy.text(text)?;
            }
            0
        }
        Ast::Subexpr { lhs, rhs, .. } | Ast::And { lhs, rhs, .. } | Ast::Or { lhs, rhs, .. } => {
            child(lhs)? + child(rhs)?
        }
        // A scalar literal prevents comparing large trees. Numeric equality
        // in this engine is approximate, so exact filters use other scalars.
        Ast::Comparison {
            comparator,
            lhs,
            rhs,
            ..
        } if matches!(comparator, Comparator::Equal | Comparator::NotEqual)
            && (exact_comparison_literal(lhs) || exact_comparison_literal(rhs)) =>
        {
            child(lhs)? + child(rhs)?
        }
        // Every admitted array starts within MAX_WIDTH or is produced by a
        // projection or a bounded multiselect. Flatten and functions are absent.
        Ast::Projection { lhs, rhs, .. } => child(lhs)? + MAX_WIDTH * child(rhs)?,
        Ast::Condition {
            predicate, then, ..
        } => child(predicate)? + child(then)?,
        Ast::Not { node, .. } => child(node)?,
        Ast::MultiHash { elements, .. } if elements.len() <= MAX_SELECTIONS => {
            elements.iter().try_fold(0, |sum, entry| {
                policy.field(&entry.key)?;
                Ok(sum + child(&entry.value)?)
            })?
        }
        Ast::MultiList { elements, .. } if elements.len() <= MAX_SELECTIONS => elements
            .iter()
            .try_fold(0, |sum, entry| Ok(sum + child(entry)?))?,
        _ => return Err(QueryError::Unsupported),
    };
    if work > MAX_AST_WORK {
        return Err(QueryError::QueryLimit);
    }
    Ok(work)
}

/// Evaluate paths, array projections, scalar filters, and short multiselects.
/// The runtime has no registered functions. The policies apply to decoded
/// identifiers and strings as well as the scoped JSON selected by the caller.
pub(crate) fn evaluate(
    input: &Value,
    query: &str,
    blocked_field: impl Fn(&str) -> bool,
    blocked_text: impl Fn(&str) -> bool,
) -> Result<Value, QueryError> {
    // The recursive library parser runs before its AST is available to inspect.
    // Count punctuation conservatively, including characters inside literals.
    if query.len() > MAX_QUERY_BYTES
        || query
            .bytes()
            .filter(|byte| b"!&()*,.<>?[]{}|:-=".contains(byte))
            .count()
            > MAX_SYNTAX_BYTES
    {
        return Err(QueryError::QueryLimit);
    }
    if query.trim().is_empty() {
        return Err(QueryError::Syntax);
    }
    let policy = Policy {
        blocked_field: &blocked_field,
        blocked_text: &blocked_text,
    };
    policy.text(query)?;
    let runtime = Runtime::new();
    let expression = runtime.compile(query).map_err(|_| QueryError::Syntax)?;
    ast_work(expression.as_ast(), 0, &policy)?;
    InputBudget {
        nodes: MAX_INPUT_NODES,
        text_bytes: MAX_JSON_BYTES,
    }
    .inspect(input, 0, &policy)?;
    check_json_size(input, QueryError::InputLimit)?;
    let result = expression
        .search(input)
        .map_err(|_| QueryError::Evaluation)?;
    // Count serialized bytes without allocating an output buffer. The engine's
    // temporary tree is already bounded by the admitted input and AST work.
    check_json_size(&result, QueryError::OutputLimit)?;
    serde_json::to_value(result).map_err(|_| QueryError::Evaluation)
}

#[cfg(test)]
mod tests {
    use super::{QueryError, evaluate};
    use serde_json::{Value, json};

    fn query(input: &Value, expression: &str) -> Result<Value, QueryError> {
        evaluate(
            input,
            expression,
            |field| field.eq_ignore_ascii_case("private_field"),
            |text| text.contains("private-value"),
        )
    }

    #[test]
    fn selects_and_projects_without_coercing_input() {
        let input = json!({"rows": [
            {"active":true, "id":"01", "total":7},
            {"active":false, "id":"02", "total":17}
        ]});
        assert_eq!(query(&input, "rows[*].id"), Ok(json!(["01", "02"])));
        assert_eq!(query(&input, "rows[-1].total"), Ok(json!(17)));
        assert_eq!(query(&input, "missing"), Ok(Value::Null));
        assert_eq!(
            query(&json!({"id": 9_007_199_254_740_993_u64}), "id"),
            Ok(json!(9_007_199_254_740_993_u64)),
        );
        assert_eq!(
            query(&input, "rows[?active == `true`].{item:id,total:total}"),
            Ok(json!([{"item":"01","total":7}])),
        );
    }

    #[test]
    fn denies_unsupported_structures_in_any_branch() {
        for expression in [
            "a || sort(a)",
            "a[].id",
            "a[0:3].id",
            "a[80]",
            "a == b",
            "a == `9007199254740993`",
            "a > `2`",
            "`[1, 2]`",
        ] {
            assert_eq!(
                query(&json!({"a":[1,2]}), expression),
                Err(QueryError::Unsupported),
                "{expression}",
            );
        }
        assert_eq!(query(&json!({}), "a["), Err(QueryError::Syntax));
    }

    #[test]
    fn denies_sensitive_data_before_evaluation() {
        let input = json!({"allowed": 1});
        for expression in [
            "private_field",
            r#""priva\u0074e_field""#,
            "{private_field:allowed}",
            r#"`"private\u002dvalue"`"#,
        ] {
            assert_eq!(query(&input, expression), Err(QueryError::SensitiveData));
        }
        for input in [
            json!({"allowed": 1, "nested": {"private_FIELD":0}}),
            json!({"allowed": 1, "nested": ["private-value"]}),
        ] {
            assert_eq!(query(&input, "allowed"), Err(QueryError::SensitiveData));
        }
    }

    #[test]
    fn rejects_large_inputs_queries_and_results() {
        let empty = json!({});
        for expression in [
            "a".repeat(257),
            "!".repeat(65) + "a",
            "a.".repeat(18) + "b",
            "a[*].b[*].c[*].d".into(),
        ] {
            assert_eq!(query(&empty, &expression), Err(QueryError::QueryLimit));
        }
        for input in [
            json!(vec![0; 65]),
            json!(vec![vec![0; 64]; 8]),
            json!("\0".repeat(3000)),
            (0..10).fold(Value::Null, |nested, _| json!([nested])),
        ] {
            assert_eq!(query(&input, "@"), Err(QueryError::InputLimit));
        }
        assert_eq!(
            query(&json!({"a":"x".repeat(8000)}), "[a,a,a]"),
            Err(QueryError::OutputLimit)
        );
    }
}
