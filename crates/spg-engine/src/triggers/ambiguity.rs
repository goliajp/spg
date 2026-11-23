//! A query of a PL/pgSQL body that names a variable bare where a column
//! it can see has the same name, refused before it runs as PostgreSQL
//! 18.6 refuses it (see `plpgsql::conflicts`).

use alloc::borrow::Cow;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::Value;

use super::TriggerError;

/// The queries `stmt` runs, as statements: its SQL, and each subquery of
/// its expressions (in a SELECT that sees no column of its own).
fn queries_of(stmt: &spg_sql::ast::PlPgSqlStmt) -> Vec<spg_sql::ast::Statement> {
    use spg_sql::ast::{PlPgSqlStmtKind as K, SelectItem, SelectStatement, Statement};
    let select = |s: &SelectStatement| Statement::Select(s.clone());
    match &stmt.kind {
        K::EmbeddedSql(s) | K::DmlInto { stmt: s, .. } => alloc::vec![(**s).clone()],
        K::SelectInto { body, .. } => alloc::vec![select(body)],
        K::ForQuery { query, .. } => alloc::vec![(**query).clone()],
        K::ReturnQuery(query) => alloc::vec![select(query)],
        _ => super::context_text::expressions(stmt, stmt.text.as_deref().unwrap_or(""))
            .into_iter()
            .map(|(e, _)| e)
            .chain(match &stmt.kind {
                K::Assign { value, .. } => Some(value),
                _ => None,
            })
            .filter(|e| crate::subquery::expr_has_subquery(e))
            .map(|e| {
                let item = SelectItem::Expr {
                    expr: e.clone(),
                    alias: None,
                };
                let items = alloc::vec![item];
                Statement::Select(SelectStatement {
                    items,
                    ..SelectStatement::default()
                })
            })
            .collect(),
    }
}

/// `stmt`'s queries refused where one names a variable bare that a column
/// it can see is also called, as PostgreSQL refuses them.
pub(crate) fn refuse_conflicts(
    ctx: &super::BodyCtx<'_>,
    stmt: &spg_sql::ast::PlPgSqlStmt,
    locals: &BTreeMap<String, Value<'static>>,
) -> Result<(), TriggerError> {
    let Some(find) = ctx.trace.and_then(|t| t.conflicts) else {
        return Ok(());
    };
    let is_var = |n: &str| {
        let n = n.to_ascii_lowercase();
        !n.starts_with('\0') && locals.contains_key(&n)
    };
    let Some(name) = queries_of(stmt).iter().find_map(|q| find(q, &is_var)) else {
        return Ok(());
    };
    Err(TriggerError::Sql {
        function: ctx.function.into(),
        sqlstate: Cow::Borrowed("42702"),
        message: alloc::format!(
            "column reference \"{name}\" is ambiguous\nDETAIL:  It could refer to either a \
             PL/pgSQL variable or a table column."
        ),
    })
}
