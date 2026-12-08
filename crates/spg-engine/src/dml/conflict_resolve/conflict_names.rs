//! The names an `ON CONFLICT` clause writes, looked up before any index is
//! inferred: a column an inference element or the WHERE after the target
//! names is 42703 at that column, and a constraint ON CONSTRAINT names is
//! 42704 (matches PG18 behavior).

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::OnConflictClause;
use spg_storage::TableSchema;

use crate::EngineError;
use crate::eval::EvalError;

/// Refuse the first column the target's elements, then its WHERE, name
/// that `schema` does not have; `known_as` is what the statement calls
/// the table, which a qualified reference may use.
pub(super) fn refuse_missing_columns(
    schema: &TableSchema,
    known_as: &str,
    clause: &OnConflictClause,
) -> Result<(), EngineError> {
    let exprs = (clause.target.iter().map(|t| &t.expr)).chain(&clause.index_where);
    let relname = spg_sql::namespace::relname(&schema.name);
    for e in exprs {
        let mut refs = Vec::new();
        crate::select::collect_plain_column_refs(e, &mut refs);
        for c in refs.into_iter().filter(|c| !c.name.is_empty()) {
            if schema.columns.iter().any(|col| col.name == c.name) {
                continue;
            }
            match c.qualifier {
                None => {
                    return Err(EngineError::Eval(EvalError::ColumnNotFound {
                        name: c.name,
                        token: c.token,
                    }));
                }
                Some(q) if q == known_as || q == relname => {
                    return Err(EngineError::Eval(EvalError::QualifiedColumnNotFound {
                        qualifier: q,
                        column: c.name,
                        token: c.token,
                    }));
                }
                Some(_) => {}
            }
        }
    }
    Ok(())
}

/// 42704 for a constraint `ON CONSTRAINT` names that the table lacks.
pub(super) fn missing_constraint(name: &str, table_key: &str) -> EngineError {
    let table: String = spg_sql::namespace::relname(table_key).into();
    EngineError::Unsupported(alloc::format!(
        "constraint \"{name}\" for table \"{table}\" does not exist"
    ))
}
