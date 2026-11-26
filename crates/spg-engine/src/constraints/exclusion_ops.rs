//! Whether two rows conflict under an exclusion constraint: every element's
//! operator holds between the new row's value and the other's, a NULL in
//! either exempting them, as PostgreSQL 18.6 checks it. Shared by the scan
//! and the range index's probe, so both decide alike.

use spg_sql::ast::BinOp;
use spg_storage::Value;

use crate::{EngineError, eval};

/// `a op b` for an operator an exclusion constraint may use.
fn holds(op: &str, a: Value<'static>, b: Value<'static>) -> Result<bool, EngineError> {
    let binop = match op {
        "&&" => BinOp::InetOverlap,
        "=" => BinOp::Eq,
        "<>" => BinOp::NotEq,
        "~=" => BinOp::GeomSameAs,
        "@>" => BinOp::JsonContains,
        "<@" => BinOp::JsonContainedBy,
        "&<" => BinOp::OverLeft,
        "&>" => BinOp::OverRight,
        // the ranges touch without overlapping, a function in SPG's tree
        "-|-" => {
            let ctx = eval::EvalContext::new(&[], None);
            let v = eval::functions::apply_function("range_adjacent", &[a, b], &ctx)?;
            return Ok(matches!(v, Value::Bool(true)));
        }
        _ => {
            return Err(EngineError::Unsupported(alloc::format!(
                "unsupported EXCLUDE operator {op:?}"
            )));
        }
    };
    Ok(matches!(
        eval::apply_binary(binop, a, b)?,
        Value::Bool(true)
    ))
}

/// Whether `newr` and `oldr`, two distinct rows, conflict under `ex`.
pub(super) fn excl_rows_conflict(
    ex: &spg_storage::ExclusionConstraint,
    newr: &[Value<'static>],
    oldr: &[Value<'static>],
) -> Result<bool, EngineError> {
    for (pos, op) in &ex.elements {
        let a = newr.get(*pos).cloned().unwrap_or(Value::Null);
        let b = oldr.get(*pos).cloned().unwrap_or(Value::Null);
        if matches!(a, Value::Null) || matches!(b, Value::Null) || !holds(op, a, b)? {
            return Ok(false);
        }
    }
    Ok(true)
}
