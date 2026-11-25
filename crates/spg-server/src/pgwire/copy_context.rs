//! The `CONTEXT:` line PostgreSQL gives a COPY FROM row that fails: the
//! column and value when one cell would not convert, else the whole line.

use spg_engine::copy_from::CopyTarget;
use spg_engine::{Engine, EngineError};

/// `e` with the row's CONTEXT line, as PostgreSQL 18.6 words it.
pub(super) fn with_row_context(
    e: EngineError,
    engine: Option<&Engine>,
    tx_id: spg_engine::TxId,
    target: &CopyTarget,
    (line, values): (u64, &[Option<String>]),
    raw: Option<&str>,
) -> EngineError {
    let (code, msg) = super::engine_error_to_wire(&e);
    let table = spg_sql::namespace::relname(&target.table);
    let cell = (code == "22P02" || code == "22003" || code == "22007" || code == "22008")
        .then(|| engine?.copy_input_failure(tx_id, target, values))
        .flatten();
    // a NULL a column's domain refuses is named by that column
    let null_refused = (code == "23502")
        .then(|| engine?.copy_null_refused(tx_id, target, values))
        .flatten();
    let context = match (cell, null_refused) {
        (Some((column, value)), _) => {
            format!("COPY {table}, line {line}, column {column}: \"{value}\"")
        }
        (None, Some(column)) => format!("COPY {table}, line {line}, column {column}: null input"),
        (None, None) => {
            let text = raw.map_or_else(
                || {
                    values
                        .iter()
                        .map(|v| v.as_deref().unwrap_or("\\N"))
                        .collect::<Vec<_>>()
                        .join("\t")
                },
                |r| r.trim_end_matches(['\n', '\r']).to_string(),
            );
            format!("COPY {table}, line {line}: \"{text}\"")
        }
    };
    EngineError::Raised {
        sqlstate: code.into_owned().into(),
        message: format!("{msg}\nCONTEXT:  {context}"),
    }
}
