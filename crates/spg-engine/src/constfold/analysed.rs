//! The decided side of an AND or OR is dropped after analysis, not before.
//!
//! PostgreSQL 18.6 raises every error of its parse analysis whatever a
//! constant beside it decides: `WHERE m = 'nope' AND false` refuses the
//! enum label, `WHERE nosuch = 1 OR true` the column, `WHERE count(*) > 0
//! AND false` the aggregate. Only what would fail while running is skipped
//! (`WHERE a / b > 0 AND false` divides nothing). SPG's checks run on the
//! statement this pass hands on, so a side folded away was never checked.

use spg_sql::ast::{BinOp, Expr, Literal, Statement};

use super::connective::decides_a_side;
use super::fold_statement;
use crate::Engine;

/// Whether a fold may drop the side of an AND or OR that a constant beside
/// it decides.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Decided {
    /// Only a literal beside the constant: nothing the analysis reads is lost.
    Keep,
    /// The decided side too, for a statement that has passed analysis.
    Drop,
}

impl Engine {
    /// Fold `stmt`'s constants, dropping a decided side only when the
    /// statement as written passes analysis.
    pub(crate) fn fold_constants(&self, stmt: &mut Statement) {
        fold_statement(stmt, self.sess().speaks_mysql, Decided::Keep);
        self.drop_decided_sides(stmt);
    }

    /// Drop what a constant AND or OR decides in `stmt`, already folded
    /// under [`Decided::Keep`], when its analysis passes. A statement that
    /// fails keeps the side, and raises when it runs.
    pub(crate) fn drop_decided_sides(&self, stmt: &mut Statement) {
        if would_drop(stmt) && self.analysis_passes(stmt) {
            fold_statement(stmt, self.sess().speaks_mysql, Decided::Drop);
        }
    }

    /// Whether the checks a statement owes before it reads a row pass.
    /// Locks and privileges are not asked: they belong to the run.
    fn analysis_passes(&self, stmt: &Statement) -> bool {
        let cat = self.active_catalog();
        match stmt {
            Statement::Select(s) => {
                // the relations of its subqueries too, which a subquery
                // that runs is refused for when it runs (`EXISTS (SELECT 1
                // FROM nosuch) AND false`)
                self.validate_from_relations(s, cat).is_ok()
                    && crate::unread::refuse_bad_using(cat, s).is_ok()
                    && crate::unread::refuse_missing_names(cat, s).is_ok()
                    && crate::select::validate_aggregate_placement(s, cat, self.sess().speaks_mysql)
                        .is_ok()
                    && self.validate_before_scan(s).is_ok()
            }
            Statement::Update(u) => self.validate_update(u, cat).is_ok(),
            Statement::Delete(d) => self.validate_delete(d, cat).is_ok(),
            Statement::Explain(x) => self.analysis_passes(&x.inner),
            _ => true,
        }
    }
}

/// Whether [`Decided::Drop`] would drop from `stmt`, folded under
/// [`Decided::Keep`], a side that is not a literal.
fn would_drop(stmt: &Statement) -> bool {
    let where_drops = |w: &Expr| {
        let cs = conjuncts(w);
        decides_a_side(w)
            || (cs.iter().any(|c| is_false_or_null(c))
                && cs.iter().any(|c| !matches!(c, Expr::Literal(_))))
    };
    match stmt {
        Statement::Select(s) => {
            s.where_.as_ref().is_some_and(where_drops)
                || s.items.iter().any(|it| {
                    matches!(it, spg_sql::ast::SelectItem::Expr { expr, .. }
                        if decides_a_side(expr))
                })
                || s.from.as_ref().is_some_and(|f| {
                    (f.joins.iter().filter_map(|j| j.on.as_ref())).any(decides_a_side)
                })
        }
        Statement::Update(u) => u.where_.as_ref().is_some_and(where_drops),
        Statement::Delete(d) => d.where_.as_ref().is_some_and(where_drops),
        Statement::Explain(x) => would_drop(&x.inner),
        _ => false,
    }
}

pub(super) fn conjuncts(w: &Expr) -> alloc::vec::Vec<&Expr> {
    let (mut out, mut todo) = (alloc::vec::Vec::new(), alloc::vec![w]);
    while let Some(c) = todo.pop() {
        match c {
            Expr::Binary {
                lhs,
                op: BinOp::And,
                rhs,
            } => todo.extend([&**lhs, &**rhs]),
            other => out.push(other),
        }
    }
    out
}

pub(super) fn is_false_or_null(e: &Expr) -> bool {
    matches!(e, Expr::Literal(Literal::Bool(false) | Literal::Null))
}
