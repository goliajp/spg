//! `ON CONFLICT … DO UPDATE` sees the target table and `EXCLUDED` at once,
//! and `EXCLUDED` has every column the table has, so an unqualified column
//! in a SET value or the WHERE names both: PostgreSQL 18.6 refuses it
//! (42702) where SPG read the target's.

use spg_sql::ast::{OnConflictAction, OnConflictClause};
use spg_storage::ColumnSchema;

use crate::EngineError;
use crate::eval::EvalError;

pub(crate) fn refuse_unqualified(
    clause: &OnConflictClause,
    columns: &[ColumnSchema],
) -> Result<(), EngineError> {
    let OnConflictAction::Update {
        assignments,
        where_,
    } = &clause.action
    else {
        return Ok(());
    };
    let (mut found, mut unstored) = (None, None);
    let exprs = assignments.iter().map(|(_, e)| e).chain(where_.iter());
    for e in exprs {
        crate::expr_analysis::visit_expr_columns_and_subqueries(
            e,
            &mut |c| {
                let named = c.qualifier.is_none() && columns.iter().any(|col| col.name == c.name);
                // the incoming row is not a stored one, and has no system column
                let excluded = c.qualifier.as_deref() == Some("excluded");
                if excluded && unstored.is_none() && crate::select::is_system_column(&c.name) {
                    unstored = Some(c.clone());
                }
                if named && found.is_none() {
                    found = Some(c.clone());
                }
            },
            &mut |_| {},
        );
        if let Some(c) = unstored {
            return Err(EngineError::Eval(EvalError::QualifiedColumnNotFound {
                qualifier: "excluded".into(),
                column: c.name,
                token: c.token,
            }));
        }
        if let Some(c) = found {
            let detail = alloc::format!("column reference \"{}\" is ambiguous", c.name);
            return Err(EngineError::At {
                token: c.token,
                inner: alloc::boxed::Box::new(EngineError::Eval(EvalError::TypeMismatch {
                    detail,
                })),
            });
        }
    }
    Ok(())
}
