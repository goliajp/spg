//! The CHECK clauses of a table in SHOW CREATE TABLE and
//! `information_schema.check_constraints`.

use alloc::string::String;
use alloc::vec::Vec;

use super::render;

/// An expression as the catalog lists it, its quotes and backslashes
/// escaped, where SHOW CREATE TABLE writes it plain.
pub(crate) fn escaped(text: &str) -> String {
    text.replace('\\', "\\\\").replace('\'', "\\'")
}

/// The CHECK clauses of a table, by name, as MySQL lists them.
pub(crate) fn check_clauses(
    t: &spg_storage::Table,
    shown: &str,
) -> Result<Vec<(String, String)>, crate::EngineError> {
    let names = crate::system_catalog::pg_check_connames(t, shown, &t.schema().checks);
    let mut out = Vec::with_capacity(names.len());
    for (n, c) in names.into_iter().zip(&t.schema().checks) {
        let e = spg_sql::parser::parse_expression(&c.expr).map_err(crate::EngineError::Parse)?;
        out.push((n, render(&e, &t.schema().columns)));
    }
    out.sort();
    Ok(out)
}

/// MySQL's `information_schema.check_constraints`: one row per CHECK of
/// the tables `keys` names, with its clause as MySQL writes it.
pub(crate) fn check_constraints_view(
    cat: &spg_storage::Catalog,
    db: &str,
    keys: &[String],
) -> Result<
    (
        Vec<spg_storage::ColumnSchema>,
        Vec<spg_storage::Row<'static>>,
    ),
    crate::EngineError,
> {
    use spg_storage::{ColumnSchema, DataType, Row, Value};
    let schema = [
        "constraint_catalog",
        "constraint_schema",
        "constraint_name",
        "check_clause",
    ]
    .into_iter()
    .map(|n| ColumnSchema::new(n, DataType::Text, false))
    .collect();
    let mut rows = Vec::new();
    for key in keys {
        let (Some(t), Some(shown)) = (cat.get_by_key(key), cat.listed_name(key)) else {
            continue;
        };
        for (name, clause) in check_clauses(t, shown)? {
            let escaped = escaped(&clause);
            rows.push(Row::new(alloc::vec![
                Value::text("def"),
                Value::text(String::from(db)),
                Value::text(name),
                Value::text(escaped),
            ]));
        }
    }
    Ok((schema, rows))
}
