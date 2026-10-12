//! A timestamptz meeting a timestamp or a date in a comparison, a
//! difference, an IN list or greatest/least: PostgreSQL 18.6 casts the
//! zone-free side to timestamptz, reading it as a wall clock in the session
//! zone. SPG holds all three as one kind of value, so the cast is written
//! into the statement where the types meet.

use alloc::boxed::Box;
use alloc::vec::Vec;

use spg_sql::ast::{BinOp, CastTarget, Cte, CteBody, Expr, SelectItem, SelectStatement, Statement};
use spg_storage::{Catalog, ColumnSchema, DataType};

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

/// Cast each zone-free operand of `ops` when one of them is a timestamptz.
fn widen(ops: Vec<&mut Expr>, cols: &[ColumnSchema]) {
    let types: Vec<_> = ops
        .iter()
        .map(|e| crate::describe::describe_expr_type(e, cols))
        .collect();
    if !types.contains(&Some(DataType::Timestamptz)) {
        return;
    }
    for (e, t) in ops.into_iter().zip(types) {
        if zone_free(t) {
            cast(e);
        }
    }
}

/// What a subquery needs to see its own FROM: the catalog and the CTEs
/// in scope. Without it subqueries are left alone.
type Scope<'a> = Option<(&'a Catalog, &'a [Cte])>;

/// The casts for one expression, outside any statement (a PL/pgSQL
/// condition), with `cols` in scope.
pub(crate) fn widen_expr(e: &mut Expr, cols: &[ColumnSchema]) {
    rewrite(e, cols, None);
}

fn rewrite(e: &mut Expr, cols: &[ColumnSchema], scope: Scope<'_>) {
    crate::expr_analysis::rewrite_nodes_mut(e, &mut |n| {
        match n {
            Expr::Binary {
                lhs,
                op:
                    BinOp::Eq
                    | BinOp::NotEq
                    | BinOp::Lt
                    | BinOp::LtEq
                    | BinOp::Gt
                    | BinOp::GtEq
                    | BinOp::IsDistinctFrom
                    | BinOp::IsNotDistinctFrom
                    | BinOp::Sub,
                rhs,
            } => {
                widen(alloc::vec![&mut **lhs, &mut **rhs], cols);
            }
            Expr::InList { expr, list, .. } => {
                widen(
                    core::iter::once(&mut **expr)
                        .chain(list.iter_mut())
                        .collect(),
                    cols,
                );
            }
            Expr::FunctionCall { name, args, .. }
                if ["greatest", "least", "coalesce", "nullif"]
                    .iter()
                    .any(|f| name.eq_ignore_ascii_case(f)) =>
            {
                widen(args.iter_mut().collect(), cols);
            }
            Expr::AnyAll { expr, array, .. } => {
                if let Expr::Array(items) = &mut **array {
                    widen(
                        core::iter::once(&mut **expr)
                            .chain(items.iter_mut())
                            .collect(),
                        cols,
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
    let mut cols: Vec<ColumnSchema> = s
        .from
        .iter()
        .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)))
        .filter_map(|t| {
            let typing = crate::describe_sample::Typing::Static;
            crate::describe::relation_columns(t, cat, typing, &refs, 0)
        })
        .flatten()
        .collect();
    cols.extend(outer.iter().cloned());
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
        .filter_map(|j| j.on.as_mut());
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

impl Engine {
    /// Cast the zone-free side of each place a timestamptz meets a
    /// timestamp or a date.
    pub(crate) fn cast_zone_free_operands(&self, stmt: &mut Statement) {
        let cat = &self.world.catalog;
        let (table, qualified, exprs): (_, _, Vec<&mut Expr>) = match stmt {
            Statement::Select(s) => return select(s, &[], cat, &[]),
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
