//! A timestamptz meeting a timestamp or a date in a comparison, a
//! difference, an IN list or greatest/least: PostgreSQL 18.6 casts the
//! zone-free side to timestamptz, reading it as a wall clock in the session
//! zone. SPG holds all three as one kind of value, so the cast is written
//! into the statement where the types meet.

use alloc::boxed::Box;
use alloc::vec::Vec;

use spg_sql::ast::{BinOp, CastTarget, Expr, SelectItem, SelectStatement, Statement};
use spg_storage::{ColumnSchema, DataType};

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

fn rewrite(e: &mut Expr, cols: &[ColumnSchema], cat: &spg_storage::Catalog) {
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
            Expr::ScalarSubquery(s) | Expr::Exists { subquery: s, .. } => select(s, cols, cat),
            Expr::InSubquery { expr, subquery, .. } => {
                rewrite(expr, cols, cat);
                select(subquery, cols, cat);
                return true;
            }
            _ => {}
        }
        false
    });
}

/// `s` with the columns of its FROM in scope, then those of `outer`.
fn select(s: &mut SelectStatement, outer: &[ColumnSchema], cat: &spg_storage::Catalog) {
    let mut cols = crate::select::from_columns(cat, s).into_owned();
    cols.extend(outer.iter().cloned());
    for item in &mut s.items {
        if let SelectItem::Expr { expr, .. } = item {
            rewrite(expr, &cols, cat);
        }
    }
    let joins = s
        .from
        .iter_mut()
        .flat_map(|f| f.joins.iter_mut())
        .filter_map(|j| j.on.as_mut());
    for e in joins.chain(s.where_.as_mut()).chain(s.having.as_mut()) {
        rewrite(e, &cols, cat);
    }
    for o in &mut s.order_by {
        rewrite(&mut o.expr, &cols, cat);
    }
    for (_, u) in &mut s.unions {
        select(u, outer, cat);
    }
}

impl Engine {
    /// Cast the zone-free side of each place a timestamptz meets a
    /// timestamp or a date.
    pub(crate) fn cast_zone_free_operands(&self, stmt: &mut Statement) {
        let cat = &self.world.catalog;
        let (table, qualified, exprs): (_, _, Vec<&mut Expr>) = match stmt {
            Statement::Select(s) => return select(s, &[], cat),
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
            rewrite(e, cols, cat);
        }
    }
}
