use crate::model::{Error, MAX_PAYLOAD_BYTES, Result, valid_id};
use rusqlite::fallible_iterator::FallibleIterator;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::limits::Limit;
use rusqlite::types::ValueRef;
use rusqlite::{Batch, Connection, ErrorCode, params};
use serde_json::{Map, Number, Value};
use std::collections::BTreeSet;

const MAX_INPUT_ROWS: usize = 2_048;
const MAX_OUTPUT_ROWS: usize = 1_024;

fn authorize(context: AuthContext<'_>) -> Authorization {
    match context.action {
        AuthAction::Select => Authorization::Allow,
        AuthAction::Read {
            table_name: "input1" | "input2",
            column_name,
        } if context.accessor.is_none()
            && (context.database_name == Some("main")
                || (context.database_name.is_none() && column_name.is_empty())) =>
        {
            // SQLite reports a table-only read without schema or column for
            // COUNT(*) and for some primary-key scans.
            Authorization::Allow
        }
        AuthAction::Function {
            function_name:
                "abs" | "avg" | "coalesce" | "count" | "json_array_length" | "json_extract"
                | "json_type" | "length" | "like" | "lower" | "max" | "min" | "nullif" | "round" | "sum"
                | "trim" | "upper",
        } => Authorization::Allow,
        _ => Authorization::Deny,
    }
}

fn query_error(error: rusqlite::Error) -> Error {
    let message = match error.sqlite_error_code() {
        Some(ErrorCode::OperationInterrupted) => "merge_sql exceeded its execution budget",
        Some(ErrorCode::TooBig) => "merge_sql value exceeds the size limit",
        _ => {
            "merge_sql requires one read-only SELECT over input1 and input2 with supported functions"
        }
    };
    Error::Invalid(message.into())
}

fn value(cell: ValueRef<'_>) -> Result<Value> {
    match cell {
        ValueRef::Null => Ok(Value::Null),
        ValueRef::Integer(value) => Ok(Value::from(value)),
        ValueRef::Real(value) => Number::from_f64(value)
            .map(Value::Number)
            .ok_or_else(|| Error::Invalid("merge_sql returned a non-finite number".into())),
        ValueRef::Text(bytes) => std::str::from_utf8(bytes)
            .map(|text| Value::String(text.to_owned()))
            .map_err(|_| Error::Invalid("merge_sql returned text that is not UTF-8".into())),
        ValueRef::Blob(_) => Err(Error::Invalid(
            "merge_sql does not return binary data".into(),
        )),
    }
}

pub(super) fn merge(query: &str, first: &[Value], second: &[Value]) -> Result<Vec<Value>> {
    if first.len() + second.len() > MAX_INPUT_ROWS {
        return Err(Error::Invalid(
            "merge_sql accepts at most 2048 input rows per item".into(),
        ));
    }
    let mut db = Connection::open_in_memory()?;
    db.set_limit(Limit::SQLITE_LIMIT_LENGTH, 2 * MAX_PAYLOAD_BYTES as i32)?;
    db.set_limit(Limit::SQLITE_LIMIT_COLUMN, 32)?;
    db.set_limit(Limit::SQLITE_LIMIT_EXPR_DEPTH, 40)?;
    db.set_limit(Limit::SQLITE_LIMIT_VDBE_OP, 10_000)?;
    db.execute_batch(
        "PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY;
        CREATE TABLE input1(position INTEGER PRIMARY KEY, value TEXT NOT NULL);
        CREATE TABLE input2(position INTEGER PRIMARY KEY, value TEXT NOT NULL);",
    )?;
    let tx = db.transaction()?;
    for (sql, rows) in [
        ("INSERT INTO input1 VALUES (?1, ?2)", first),
        ("INSERT INTO input2 VALUES (?1, ?2)", second),
    ] {
        let mut insert = tx.prepare(sql)?;
        for (position, item) in rows.iter().enumerate() {
            insert
                .execute(params![position, item.to_string()])
                .map_err(query_error)?;
        }
    }
    tx.commit()?;
    db.execute_batch("PRAGMA query_only=ON;")?;
    db.authorizer(Some(authorize));
    let mut progress_ticks = 0;
    db.progress_handler(
        250,
        Some(move || {
            progress_ticks += 1;
            progress_ticks >= 1_000
        }),
    );

    let mut batch = Batch::new(&db, query);
    let mut statement = batch
        .next()
        .map_err(query_error)?
        .ok_or_else(|| Error::Invalid("merge_sql requires a SELECT statement".into()))?;
    if batch.next().map_err(query_error)?.is_some()
        || !statement.readonly()
        || statement.is_explain() != 0
        || statement.parameter_count() != 0
    {
        return Err(Error::Invalid(
            "merge_sql requires one SELECT without parameters".into(),
        ));
    }
    let names: Vec<_> = statement
        .column_names()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let mut seen = BTreeSet::new();
    if names.is_empty()
        || names
            .iter()
            .any(|name| !valid_id(name) || !seen.insert(name))
    {
        return Err(Error::Invalid(
            "merge_sql requires distinct result column names; use AS to name computed columns"
                .into(),
        ));
    }

    let mut rows = statement.query([]).map_err(query_error)?;
    let mut output = Vec::new();
    let mut bytes = 2;
    while let Some(row) = rows.next().map_err(query_error)? {
        if output.len() == MAX_OUTPUT_ROWS {
            return Err(Error::Invalid(
                "merge_sql exceeds 1024 result rows per item".into(),
            ));
        }
        let fields: Result<Map<_, _>> = names
            .iter()
            .enumerate()
            .map(|(index, name)| {
                Ok((
                    name.clone(),
                    value(row.get_ref(index).map_err(query_error)?)?,
                ))
            })
            .collect();
        let result = Value::Object(fields?);
        bytes += result.to_string().len() + usize::from(!output.is_empty());
        if bytes > MAX_PAYLOAD_BYTES {
            return Err(Error::Invalid(
                "merge_sql result exceeds the payload size limit".into(),
            ));
        }
        output.push(result);
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn selects_bound_json_rows_and_rejects_unavailable_operations() {
        let a = [
            json!({"id": 2, "label": "quoted ' value"}),
            json!({"id": 1}),
        ];
        let b = [json!({"id": 2, "amount": 4})];
        let found = merge(
            "SELECT json_extract(a.value, '$.label') AS label,
            json_extract(b.value, '$.amount') AS amount FROM input1 a LEFT JOIN input2 b
            ON json_extract(a.value, '$.id') = json_extract(b.value, '$.id') ORDER BY a.position",
            &a,
            &b,
        )
        .unwrap();
        assert_eq!(
            found,
            [
                json!({"label": "quoted ' value", "amount": 4}),
                json!({"label": null, "amount": null})
            ]
        );
        assert_eq!(
            merge("SELECT count(*) AS total FROM input1", &a, &b).unwrap(),
            [json!({"total": 2})]
        );
        for query in [
            "DELETE FROM input1",
            "SELECT name FROM sqlite_schema",
            "SELECT random() AS n",
            "SELECT position FROM input1; SELECT position FROM input2",
            "SELECT 1 AS repeated, 2 AS repeated",
            "SELECT ? AS parameter",
            "EXPLAIN SELECT position FROM input1",
        ] {
            assert!(merge(query, &a, &b).is_err(), "{query}");
        }
    }

    #[test]
    fn caps_result_rows_and_query_operations() {
        let input = vec![json!(0); 1_025];
        let row_limit = merge("SELECT position FROM input1", &input, &[]).unwrap_err();
        assert!(row_limit.to_string().contains("1024"), "{row_limit}");
        let input = vec![json!(0); 512];
        let query_limit = merge(
            "SELECT count(*) AS total FROM input1 CROSS JOIN input2",
            &input,
            &input,
        )
        .unwrap_err();
        assert!(
            query_limit.to_string().contains("execution budget"),
            "{query_limit}"
        );
    }
}
