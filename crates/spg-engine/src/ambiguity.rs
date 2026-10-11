//! A name that could mean two things. A bare column two of a statement's
//! own items have is PostgreSQL's 42702 `column reference "id" is
//! ambiguous`; an ORDER BY name two different outputs carry is its
//! `ORDER BY "id" is ambiguous`.

use alloc::string::String;

use spg_sql::ast::SelectStatement;

use crate::derived_qualifiers::Source;
use crate::eval::EvalError;
use crate::{Engine, EngineError};

/// The ORDER BY refusal, at the name's position; MySQL is left as it was.
pub(crate) fn refuse_ambiguous_output_name(
    stmt: &SelectStatement,
    mysql: bool,
) -> Result<(), EngineError> {
    match crate::orderby::ambiguous_output_name(stmt) {
        Some(c) if !mysql => Err(EngineError::At {
            token: c.token,
            inner: alloc::boxed::Box::new(EngineError::Eval(EvalError::TypeMismatch {
                detail: alloc::format!("ORDER BY \"{}\" is ambiguous", c.name),
            })),
        }),
        _ => Ok(()),
    }
}

impl Engine {
    /// A bare name two of this statement's own items have. A USING or
    /// NATURAL join merges its name, and a DML statement's `old` and `new`
    /// are its target again.
    pub(crate) fn ambiguous(
        &self,
        from: &spg_sql::ast::FromClause,
        sources: &[(String, Source<'_>)],
        c: &spg_sql::ast::ColumnName,
    ) -> bool {
        let merged = from.joins.iter().any(|j| {
            j.natural
                || j.using_cols
                    .as_ref()
                    .is_some_and(|u| u.iter().any(|n| self.col_name_eq(n, &c.name)))
        });
        if self.sess().speaks_mysql || merged {
            return false;
        }
        let target = &sources[0].1;
        let mut owners = sources.iter().enumerate().filter(|(i, (a, t))| {
            let again = *i > 0
                && matches!(a.as_str(), "old" | "new")
                && crate::column_hint::same_table(t, target);
            !again && self.source_has(t, &c.name)
        });
        owners.next().is_some() && owners.next().is_some()
    }
}
