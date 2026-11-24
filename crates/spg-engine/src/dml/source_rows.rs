//! The source row a target row of `UPDATE … FROM` or `DELETE … USING`
//! joins, read once when the target row is matched: SET and RETURNING read
//! their source columns from it. RETURNING read them again after the
//! write, so a join the write changed found nothing, or another row.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    ColumnName, Expr, LimitExpr, SelectItem, SelectStatement, SrcToken, UpdateFromSources,
};
use spg_storage::{ColumnSchema, Row, Value};

use crate::eval::EvalContext;
use crate::{CancelToken, Engine, EngineError, QueryResult};

/// What a statement reads of its sources, and the rows read so far.
pub(super) struct SourceRows {
    select: SelectStatement,
    /// SET, with each source column the column of the source row it reads
    pub(super) set: Vec<Expr>,
    pub(super) returning: Option<Vec<SelectItem>>,
    pub(super) columns: Vec<ColumnSchema>,
    /// by the position of the target row
    pub(super) rows: BTreeMap<usize, Vec<Value<'static>>>,
}

/// Is `s` a source column's subquery: the statement's FROM and condition,
/// and one item?
fn reads_a_source(s: &SelectStatement, join: &SelectStatement) -> bool {
    s.items.len() == 1
        && s.group_by.is_none()
        && s.unions.is_empty()
        && s.order_by.is_empty()
        && join.from == s.from
        && join.where_ == s.where_
}

fn take_reads(e: &mut Expr, join: &SelectStatement, items: &mut Vec<Expr>) {
    let _ = e.for_each_node_mut::<()>(
        &mut |n| {
            if let Expr::ScalarSubquery(s) = n
                && reads_a_source(s, join)
                && let Some(SelectItem::Expr { expr, .. }) = s.items.first()
            {
                let at = items.iter().position(|i| i == expr).unwrap_or_else(|| {
                    items.push(expr.clone());
                    items.len() - 1
                });
                *n = Expr::Column(ColumnName {
                    token: SrcToken::NONE,
                    qualifier: None,
                    name: format!("__agg_src{at}"),
                });
            }
            Ok(())
        },
        &mut |_| Ok(()),
    );
}

impl SourceRows {
    /// `None` when neither `set` nor `returning` reads a source column.
    pub(super) fn of(
        src: Option<&UpdateFromSources>,
        set: &[(String, Expr)],
        returning: Option<&Vec<SelectItem>>,
    ) -> Option<Self> {
        let src = src?;
        let mut select = SelectStatement {
            from: Some(src.from.clone()),
            where_: src.sub_where.clone(),
            limit: Some(LimitExpr::Literal(1)),
            ..SelectStatement::default()
        };
        let mut items = Vec::new();
        let mut set: Vec<Expr> = set.iter().map(|(_, e)| e.clone()).collect();
        let mut returning = returning.cloned();
        for e in &mut set {
            take_reads(e, &select, &mut items);
        }
        for it in returning.iter_mut().flatten() {
            if let SelectItem::Expr { expr, .. } = it {
                take_reads(expr, &select, &mut items);
            }
        }
        if items.is_empty() {
            return None;
        }
        select.items = items
            .into_iter()
            .map(|expr| SelectItem::Expr { expr, alias: None })
            .collect();
        Some(Self {
            select,
            set,
            returning,
            columns: Vec::new(),
            rows: BTreeMap::new(),
        })
    }

    /// The source columns as RETURNING items that read them, named as the
    /// columns of a source row are.
    pub(super) fn reads(&self) -> Vec<SelectItem> {
        let read = |(n, item): (usize, &SelectItem)| match item {
            SelectItem::Expr { expr, .. } => {
                let mut one = self.select.clone();
                one.items = alloc::vec![SelectItem::Expr {
                    expr: expr.clone(),
                    alias: None,
                }];
                Some(SelectItem::Expr {
                    expr: Expr::ScalarSubquery(alloc::boxed::Box::new(one)),
                    alias: Some(format!("__agg_src{n}")),
                })
            }
            _ => None,
        };
        let items = self.select.items.iter().enumerate();
        items.filter_map(read).collect()
    }

    /// RETURNING, with the source row `values` in place of its columns.
    pub(super) fn returning_of(
        &self,
        columns: &[ColumnSchema],
        values: &[Value<'static>],
    ) -> Result<Vec<SelectItem>, EngineError> {
        let mut items = self.returning.clone().unwrap_or_default();
        for it in &mut items {
            let SelectItem::Expr { expr, .. } = it else {
                continue;
            };
            expr.for_each_node_mut::<EngineError>(
                &mut |n| {
                    if let Expr::Column(c) = n
                        && let Some(k) = columns.iter().position(|s| s.name == c.name)
                    {
                        *n =
                            crate::substitute::value_to_literal_expr_permissive(values[k].clone())?;
                    }
                    Ok(())
                },
                &mut |_| Ok(()),
            )?;
        }
        Ok(items)
    }

    pub(super) fn row(&self, at: usize) -> Vec<Value<'static>> {
        let none = || alloc::vec![Value::Null; self.columns.len()];
        self.rows.get(&at).cloned().unwrap_or_else(none)
    }
}

impl Engine {
    /// Read the source row of the target row at `at`, which is `row` under
    /// `ctx`.
    pub(super) fn read_source_row(
        &self,
        sources: &mut SourceRows,
        at: usize,
        row: &Row<'static>,
        ctx: &EvalContext<'_>,
        cancel: CancelToken<'_>,
    ) -> Result<(), EngineError> {
        let mut s = sources.select.clone();
        crate::subquery::substitute_outer_columns(&mut s, row, ctx, self.active_catalog());
        let QueryResult::Rows { columns, rows, .. } = self.exec_select_cancel(&s, cancel)? else {
            return Ok(());
        };
        sources.columns = columns;
        for (n, c) in sources.columns.iter_mut().enumerate() {
            c.name = format!("__agg_src{n}");
        }
        if let Some(first) = rows.into_iter().next() {
            sources.rows.insert(at, first.values);
        }
        Ok(())
    }

    /// The source rows of the target rows at `positions`, before they go.
    pub(super) fn read_source_rows(
        &self,
        (table, alias): (&spg_storage::Table, &str),
        table_oid: i64,
        sources: &mut SourceRows,
        positions: &[usize],
        cancel: CancelToken<'_>,
    ) -> Result<(), EngineError> {
        let cols = crate::system_columns::with_system_columns(&table.schema().columns);
        let ctx = self.ev_ctx(&cols, Some(alias));
        for &p in positions {
            let Some(row) = table.rows().get(p) else {
                continue;
            };
            let row = crate::system_columns::row_with_system_columns(table, p, row, table_oid);
            self.read_source_row(sources, p, &row, &ctx, cancel)?;
        }
        Ok(())
    }
}
