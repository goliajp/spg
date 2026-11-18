//! A string literal a vector distance compares with a vector column takes
//! that column's type before the rows are read, as PostgreSQL resolves an
//! unknown literal. Left a string, it was parsed again for every row:
//! `ORDER BY v <-> '[…]' LIMIT 10` over 20,000 rows of 32 dimensions took
//! 115 ms where `'[…]'::vector` took 27.

use alloc::vec::Vec;

use spg_sql::ast::{BinOp, CastTarget, ColumnName, Expr, Literal, SelectStatement};
use spg_storage::{ColumnSchema, DataType};

use crate::Engine;

impl Engine {
    pub(crate) fn bind_vector_literals(&self, s: &mut SelectStatement) {
        let Some(from) = &s.from else {
            return;
        };
        let cat = self.active_catalog();
        let mut tables: Vec<(&str, &[ColumnSchema])> = Vec::new();
        for t in core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table)) {
            if let Some(table) = cat.get_written(&t.name, t.qualified) {
                let alias = t.alias.as_deref().unwrap_or(t.name.as_str());
                tables.push((alias, &table.schema().columns));
            }
        }
        // a halfvec beside the parsed literal still rounds it to its own
        // precision before measuring, as pgvector does
        let vector = |c: &ColumnSchema| matches!(c.ty, DataType::Vector { .. });
        if !tables.iter().any(|(_, cols)| cols.iter().any(vector)) {
            return;
        }
        // a name more than one table has is an error of its own
        let is_vector = |c: &ColumnName| {
            tables
                .iter()
                .filter(|(alias, _)| {
                    c.qualifier
                        .as_deref()
                        .is_none_or(|q| q.eq_ignore_ascii_case(alias))
                })
                .flat_map(|(_, cols)| {
                    cols.iter()
                        .filter(|col| col.name.eq_ignore_ascii_case(&c.name))
                })
                .any(vector)
        };
        let items = s.items.iter_mut().filter_map(|i| match i {
            spg_sql::ast::SelectItem::Expr { expr, .. } => Some(expr),
            _ => None,
        });
        let orders = s.order_by.iter_mut().map(|o| &mut o.expr);
        for e in items.chain(s.where_.iter_mut()).chain(orders) {
            bind(e, &is_vector);
        }
    }
}

/// Down the operators of `e`, not into a subquery, whose columns its own
/// FROM resolves.
fn bind(e: &mut Expr, is_vector: &dyn Fn(&ColumnName) -> bool) {
    let Expr::Binary { lhs, op, rhs } = e else {
        return;
    };
    if is_distance(*op) {
        fold_cast(lhs);
        fold_cast(rhs);
        if matches!(&**lhs, Expr::Column(c) if is_vector(c)) {
            parse_in_place(rhs);
        }
        if matches!(&**rhs, Expr::Column(c) if is_vector(c)) {
            parse_in_place(lhs);
        }
    }
    bind(lhs, is_vector);
    bind(rhs, is_vector);
}

const fn is_distance(op: BinOp) -> bool {
    matches!(
        op,
        BinOp::L2Distance | BinOp::InnerProduct | BinOp::CosineDistance
    )
}

fn parse_in_place(e: &mut Expr) {
    if let Expr::Literal(Literal::String(text)) = &*e
        && let Some(v) = crate::eval::parse_vector_text(text)
    {
        *e = Expr::Literal(Literal::Vector(v));
    }
}

/// `'[…]'::vector` is a constant too, and was cast again for every row.
fn fold_cast(e: &mut Expr) {
    if let Expr::Cast {
        expr,
        target: CastTarget::Vector,
    } = e
        && matches!(&**expr, Expr::Literal(Literal::String(_)))
    {
        parse_in_place(expr);
        if let Expr::Literal(Literal::Vector(_)) = &**expr {
            *e = core::mem::replace(&mut **expr, Expr::Literal(Literal::Null));
        }
    }
}

/// Whether `s` has a string literal beside a vector distance at all: a
/// prepared statement is copied only when there may be one to bind.
pub(crate) fn may_bind(s: &SelectStatement) -> bool {
    fn has(e: &Expr) -> bool {
        let Expr::Binary { lhs, op, rhs } = e else {
            return false;
        };
        let literal = |x: &Expr| match x {
            Expr::Literal(Literal::String(_)) => true,
            Expr::Cast { expr, .. } => matches!(&**expr, Expr::Literal(Literal::String(_))),
            _ => false,
        };
        (is_distance(*op) && (literal(lhs) || literal(rhs))) || has(lhs) || has(rhs)
    }
    s.order_by.iter().any(|o| has(&o.expr))
        || s.where_.as_ref().is_some_and(has)
        || s.items
            .iter()
            .any(|i| matches!(i, spg_sql::ast::SelectItem::Expr { expr, .. } if has(expr)))
}
