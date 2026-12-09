//! A timestamptz meeting a timestamp, a date or an untyped literal in a
//! comparison, a difference, an IN list or greatest/least: PostgreSQL 18.6
//! reads the other side as a timestamptz, a wall clock in the session zone.
//! SPG holds them as one kind of value, so the cast is written where they meet.

use alloc::boxed::Box;
use alloc::vec::Vec;

use spg_sql::ast::{
    BinOp, CastTarget, Cte, CteBody, Expr, Literal, SelectItem, SelectStatement, Statement,
};
use spg_storage::{Catalog, ColumnSchema, DataType, Value};

use crate::Engine;

fn zone_free(t: Option<DataType>) -> bool {
    matches!(t, Some(DataType::Timestamp | DataType::Date))
}

fn cast(e: &mut Expr) {
    let inner = core::mem::replace(e, Expr::Literal(spg_sql::ast::Literal::Null));
    *e = Expr::Cast {
        expr: Box::new(inner),
        target: CastTarget::Timestamptz,
    };
}

/// Cast each zone-free or untyped operand of `ops` when one is a timestamptz.
fn widen(ops: Vec<&mut Expr>, cols: &[ColumnSchema], scope: Scope<'_>) {
    let cat = scope.map(|s| s.0);
    let types: Vec<_> = (ops.iter())
        .map(|e| crate::describe::describe_expr_in(e, cols, cat).map(|s| s.ty))
        .collect();
    if !types.contains(&Some(DataType::Timestamptz)) {
        return;
    }
    for (e, t) in ops.into_iter().zip(types) {
        if zone_free(t) || crate::eval::is_unknown_string_literal(e) {
            cast(e);
        }
    }
}

/// The catalog and CTEs a subquery sees its FROM by; without, it is left alone.
type Scope<'a> = Option<(&'a Catalog, &'a [Cte])>;

/// The casts for one expression outside a statement (a PL/pgSQL condition).
pub(crate) fn widen_expr(e: &mut Expr, cols: &[ColumnSchema]) {
    rewrite(e, cols, None);
}

fn rewrite(e: &mut Expr, cols: &[ColumnSchema], scope: Scope<'_>) {
    crate::expr_analysis::rewrite_nodes_mut(e, &mut |n| {
        match n {
            Expr::Binary {
                lhs,
                op:
                    op @ (BinOp::Eq
                    | BinOp::NotEq
                    | BinOp::Lt
                    | BinOp::LtEq
                    | BinOp::Gt
                    | BinOp::GtEq
                    | BinOp::IsDistinctFrom
                    | BinOp::IsNotDistinctFrom
                    | BinOp::Sub),
                rhs,
            } => {
                if let Some(pairs) = crate::row_compare::pairs_mut(*op, lhs, rhs) {
                    pairs.for_each(|(l, r)| widen(alloc::vec![l, r], cols, scope));
                } else {
                    widen(alloc::vec![&mut **lhs, &mut **rhs], cols, scope);
                }
            }
            Expr::InList { expr, list, .. } => {
                widen(
                    core::iter::once(&mut **expr)
                        .chain(list.iter_mut())
                        .collect(),
                    cols,
                    scope,
                );
            }
            Expr::FunctionCall { name, args, syntax } => match name.to_ascii_lowercase().as_str() {
                "greatest" | "least" | "coalesce" | "nullif" => {
                    widen(args.iter_mut().collect(), cols, scope)
                }
                // any other call's arguments as the overload it reaches takes them
                _ => crate::default_text::widen_call(name, *syntax, args, cols, scope.map(|s| s.0)),
            },
            Expr::AnyAll { expr, array, .. } => {
                if let Expr::Array(items) = &mut **array {
                    widen(
                        core::iter::once(&mut **expr)
                            .chain(items.iter_mut())
                            .collect(),
                        cols,
                        scope,
                    );
                }
            }
            Expr::ScalarSubquery(s) | Expr::Exists { subquery: s, .. } => {
                if let Some((cat, ctes)) = scope {
                    select(s, cols, cat, ctes);
                }
            }
            Expr::InSubquery { expr, subquery, .. } => {
                rewrite(expr, cols, scope);
                if let Some((cat, ctes)) = scope {
                    select(subquery, cols, cat, ctes);
                }
                return true;
            }
            _ => {}
        }
        false
    });
}

/// `s` with the columns of its FROM in scope, then those of `outer`.
fn select(s: &mut SelectStatement, outer: &[ColumnSchema], cat: &Catalog, outer_ctes: &[Cte]) {
    let ctes: Vec<Cte> = s.ctes.iter().chain(outer_ctes).cloned().collect();
    let refs: Vec<&Cte> = ctes.iter().collect();
    let typing = crate::describe_sample::Typing::Static;
    let cols = crate::describe::columns::in_scope(s, cat, outer, &|t| {
        crate::describe::relation_columns(t, cat, typing, &refs, 0).unwrap_or_default()
    });
    for c in &mut s.ctes {
        if let CteBody::Select(body) = &mut c.body {
            select(body, outer, cat, outer_ctes);
        }
    }
    let from = s.from.iter_mut().flat_map(|f| {
        core::iter::once(&mut f.primary).chain(f.joins.iter_mut().map(|j| &mut j.table))
    });
    for sub in from.filter_map(|t| t.lateral_subquery.as_deref_mut()) {
        select(sub, outer, cat, &ctes);
    }
    let scope = Some((cat, ctes.as_slice()));
    for item in &mut s.items {
        if let SelectItem::Expr { expr, .. } = item {
            rewrite(expr, &cols, scope);
        }
    }
    let joins = s
        .from
        .iter_mut()
        .flat_map(|f| f.joins.iter_mut())
        .filter_map(|j| j.on.as_mut())
        .chain(s.group_by.iter_mut().flatten());
    for e in joins.chain(s.where_.as_mut()).chain(s.having.as_mut()) {
        rewrite(e, &cols, scope);
    }
    for o in &mut s.order_by {
        rewrite(&mut o.expr, &cols, scope);
    }
    for (_, u) in &mut s.unions {
        select(u, outer, cat, outer_ctes);
    }
}

/// Each `<constant>::timestamptz` as the instant it names in the session zone, so an index can seek
/// on it. Only predicates: a select item keeps its cast, which names its column.
fn fold(e: &mut Expr, ctx: &crate::eval::EvalContext<'_>) {
    crate::expr_analysis::rewrite_nodes_mut(e, &mut |n| match n {
        Expr::Cast {
            expr,
            target: CastTarget::Timestamptz,
        } if crate::eval::compiled::constant_expr(expr) => {
            let row = spg_storage::Row::new(Vec::new());
            if let Ok(Value::Timestamp(micros)) = crate::eval::eval_expr(n, &row, ctx) {
                let text = alloc::format!("{}+00", crate::eval::format_timestamp(micros));
                *n = Expr::Literal(Literal::TimestampTz { micros, text });
            }
            true
        }
        Expr::ScalarSubquery(s) | Expr::Exists { subquery: s, .. } => {
            fold_select(s, ctx);
            false
        }
        _ => false,
    });
}

fn fold_select(s: &mut SelectStatement, ctx: &crate::eval::EvalContext<'_>) {
    let joins = s
        .from
        .iter_mut()
        .flat_map(|f| f.joins.iter_mut())
        .filter_map(|j| j.on.as_mut());
    for e in joins.chain(s.where_.as_mut()) {
        fold(e, ctx);
    }
    for (_, u) in &mut s.unions {
        fold_select(u, ctx);
    }
}

/// Whether the predicates of `s` hold a constant cast to timestamptz.
fn folds_any(s: &SelectStatement) -> bool {
    let mut found = false;
    let joins = s
        .from
        .iter()
        .flat_map(|f| f.joins.iter())
        .filter_map(|j| j.on.as_ref());
    for e in joins.chain(s.where_.as_ref()) {
        crate::describe::walk_expr(e, &mut |n| {
            found |= matches!(n, Expr::Cast { expr, target: CastTarget::Timestamptz }
                if crate::eval::compiled::constant_expr(expr));
        });
    }
    found || s.unions.iter().any(|(_, u)| folds_any(u))
}

impl Engine {
    /// `s` with its constant casts to timestamptz folded, copied only when
    /// it has one: a statement cached by a caller keeps them.
    pub(crate) fn zone_folded<'s>(
        &self,
        s: &'s SelectStatement,
    ) -> alloc::borrow::Cow<'s, SelectStatement> {
        if !folds_any(s) {
            return alloc::borrow::Cow::Borrowed(s);
        }
        let mut copy = s.clone();
        fold_select(&mut copy, &self.ev_ctx(&[], None));
        alloc::borrow::Cow::Owned(copy)
    }

    /// Fold the casts of constants to timestamptz in the session zone, on each
    /// execution's copy: a cached plan keeps them, as the zone can change.
    pub(crate) fn fold_zone_casts(&self, stmt: &mut Statement) {
        let ctx = self.ev_ctx(&[], None);
        match stmt {
            Statement::Select(s) => fold_select(s, &ctx),
            Statement::Update(u) => u.where_.iter_mut().for_each(|e| fold(e, &ctx)),
            Statement::Delete(d) => d.where_.iter_mut().for_each(|e| fold(e, &ctx)),
            Statement::Explain(x) => self.fold_zone_casts(&mut x.inner),
            _ => {}
        }
    }

    /// Cast the zone-free side of each place a timestamptz meets a
    /// timestamp or a date.
    pub(crate) fn cast_zone_free_operands(&self, stmt: &mut Statement) {
        // the transaction's catalog: a table it created has its columns there
        let cat = self.active_catalog();
        let (table, qualified, exprs): (_, _, Vec<&mut Expr>) = match stmt {
            Statement::Select(s) => return select(s, &[], cat, &[]),
            Statement::Explain(x) => return self.cast_zone_free_operands(&mut x.inner),
            Statement::Update(u) => (
                &u.table,
                u.table_qualified,
                u.assignments
                    .iter_mut()
                    .map(|(_, e)| e)
                    .chain(u.where_.as_mut())
                    .collect(),
            ),
            Statement::Delete(d) => (&d.table, d.table_qualified, d.where_.iter_mut().collect()),
            _ => return,
        };
        let Some(t) = cat.get_written(table, qualified) else {
            return;
        };
        let cols = &t.schema().columns;
        for e in exprs {
            rewrite(e, cols, Some((cat, &[])));
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{CancelToken, Engine, QueryResult};

    fn rows(r: QueryResult) -> alloc::vec::Vec<spg_storage::Row<'static>> {
        match r {
            QueryResult::Rows { rows, .. } => rows,
            other => panic!("{other:?}"),
        }
    }

    /// The entries that take SQL text fold the bound too: the streaming
    /// one seeks, leaving seq_scan where it was.
    #[test]
    fn the_text_entries_seek_on_a_date_bound() {
        let mut e = Engine::new();
        for sql in [
            "SET TimeZone = 'Asia/Tokyo'",
            "CREATE TABLE ev (id int, a timestamptz)",
            "INSERT INTO ev SELECT g, '2020-01-01 00:00:00+00'::timestamptz + g * interval '1 hour' \
             FROM generate_series(1, 1000) g",
            "CREATE INDEX ev_a ON ev (a)",
            "ANALYZE ev",
        ] {
            e.execute(sql).unwrap();
        }
        let scans = "SELECT seq_scan FROM pg_stat_user_tables WHERE relname = 'ev'";
        let before = rows(e.execute_readonly(scans).unwrap());
        let sql = "SELECT id FROM ev WHERE a >= '2020-02-10'::date";
        assert_eq!(rows(e.execute_readonly(sql).unwrap()).len(), 50);
        let streamed = e.execute_readonly_select_streaming(sql, CancelToken::none(), |_| Ok(()));
        assert_eq!(streamed.unwrap(), 50);
        assert_eq!(rows(e.execute_readonly(scans).unwrap()), before);
        // this entry does not count seq_scan; its plan says the same
        let plan = alloc::format!(
            "{:?}",
            rows(
                e.execute_readonly(&alloc::format!("EXPLAIN {sql}"))
                    .unwrap()
            )
        );
        assert!(plan.contains("using ev_a"), "{plan}");
    }
}
