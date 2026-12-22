//! A LATERAL subquery's rows for one left row, as a release before 9.2.0
//! ran it, for the replay of that release's log.

use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem, SelectStatement, TableRef};
use spg_storage::{ColumnSchema, Row};

use crate::{CancelToken, Engine, EngineError, QueryResult};

impl Engine {
    /// The rows with only the reads 9.1.0 spliced in; any other read of the
    /// left row fails, as it failed there.
    pub(super) fn lateral_rows_as_older_release(
        &self,
        inner: &SelectStatement,
        outer_schema: &[ColumnSchema],
        outer_row: &Row<'static>,
    ) -> Result<Vec<Row<'static>>, EngineError> {
        let (mut body, cat) = (inner.clone(), self.active_catalog());
        let outer_row =
            &*crate::subquery::outer_record::rehydrated_row(outer_row, outer_schema, cat);
        splice_select(&mut body, outer_row, outer_schema);
        let rows = || self.exec_bare_select_cancel(&body, CancelToken::none());
        match crate::unread::outer_checked::run(rows)? {
            QueryResult::Rows { rows, .. } => Ok(rows),
            _ => Err(EngineError::Unsupported(
                "LATERAL subquery must be a SELECT (cannot be a write statement)".into(),
            )),
        }
    }
}

/// A qualified read of the left row a literal, and a bare one where `stmt`
/// has no FROM; WITH bodies and row counts stay as written.
fn splice_select(
    stmt: &mut SelectStatement,
    outer_row: &Row<'static>,
    outer_schema: &[ColumnSchema],
) {
    let bare = stmt.from.is_none();
    let splice =
        |e: &mut Expr| super::substitute_outer_in_expr(e, outer_row, outer_schema, bare, false);
    for item in &mut stmt.items {
        if let SelectItem::Expr { expr, .. } = item {
            splice(expr);
        }
    }
    if let Some(from) = &mut stmt.from {
        splice_table_ref(&mut from.primary, outer_row, outer_schema);
        for j in &mut from.joins {
            splice_table_ref(&mut j.table, outer_row, outer_schema);
            j.on.iter_mut().for_each(splice);
        }
    }
    stmt.where_.iter_mut().for_each(splice);
    stmt.group_by.iter_mut().flatten().for_each(splice);
    stmt.having.iter_mut().for_each(splice);
    stmt.order_by.iter_mut().for_each(|o| splice(&mut o.expr));
    for (_, arm) in &mut stmt.unions {
        splice_select(arm, outer_row, outer_schema);
    }
}

/// The arguments of a function in FROM read the left row by bare names too.
fn splice_table_ref(t: &mut TableRef, outer_row: &Row<'static>, outer_schema: &[ColumnSchema]) {
    let splice =
        |e: &mut Expr| super::substitute_outer_in_expr(e, outer_row, outer_schema, true, false);
    if let Some((_, arg)) = t.jsonb_each_text_arg.as_mut() {
        splice(arg);
    }
    if let Some(arg) = t.unnest_expr.as_deref_mut() {
        splice(arg);
    }
    if let Some((_, args)) = t.table_fn_call.as_deref_mut() {
        args.iter_mut().for_each(splice);
    }
    t.generate_series_args.iter_mut().flatten().for_each(splice);
    if let Some(jt) = t.json_table.as_deref_mut() {
        splice(&mut jt.doc);
        jt.passing.iter_mut().for_each(|(_, e)| splice(e));
    }
    if let Some(inner) = t.lateral_subquery.as_deref_mut() {
        splice_select(inner, outer_row, outer_schema);
    }
}
