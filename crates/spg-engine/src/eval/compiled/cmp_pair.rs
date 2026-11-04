//! Two `<column> <cmp> <literal>` comparisons joined by AND or OR, the
//! shape `BETWEEN` lowers to, decided straight off the row.
//!
//! The VM builds six `Value`s a row for it and drops them. Both sides are
//! evaluated, in the VM's order, so an error surfaces exactly where the VM
//! would raise it; a comparison cannot raise at run time, which is why the
//! compiler keeps this shape eager rather than short-circuiting it.

use spg_sql::ast::BinOp;
use spg_storage::{Row, Value};

use super::{CompiledExpr, EvalError, Step};

pub(super) struct CmpPair<'c> {
    sides: [(usize, BinOp, &'c Value<'static>); 2],
    op: BinOp,
}

const fn is_cmp(op: BinOp) -> bool {
    matches!(
        op,
        BinOp::Eq | BinOp::NotEq | BinOp::Lt | BinOp::LtEq | BinOp::Gt | BinOp::GtEq
    )
}

impl CompiledExpr {
    pub(super) fn as_cmp_pair(&self) -> Option<CmpPair<'_>> {
        let [
            Step::Column(p1),
            Step::Lit(l1),
            Step::Binary(o1),
            Step::Column(p2),
            Step::Lit(l2),
            Step::Binary(o2),
            Step::Binary(op),
        ] = &self.steps[..]
        else {
            return None;
        };
        (is_cmp(*o1) && is_cmp(*o2) && matches!(op, BinOp::And | BinOp::Or)).then_some(CmpPair {
            sides: [(*p1, *o1, l1), (*p2, *o2, l2)],
            op: *op,
        })
    }
}

/// The predicate's value, by the same `apply_binary_by_ref` the VM's
/// `Binary` step tries first; `None` when it declines, and the caller
/// then runs the VM.
pub(super) fn verdict(
    pair: &CmpPair<'_>,
    row: &Row<'static>,
) -> Result<Option<Value<'static>>, EvalError> {
    let side = |(pos, op, lit): (usize, BinOp, &Value<'static>)| {
        super::super::apply_binary_by_ref(op, row.values.get(pos).unwrap_or(&Value::Null), lit)
    };
    let Some(l) = side(pair.sides[0])? else {
        return Ok(None);
    };
    let Some(r) = side(pair.sides[1])? else {
        return Ok(None);
    };
    super::super::apply_binary_by_ref(pair.op, &l, &r)
}
