//! A row count written as a parameter: `LIMIT $1`.

use spg_sql::ast::{LimitExpr, SelectStatement};

use crate::EngineError;
use crate::eval::EvalError;
use crate::substitute::Params;

/// The row counts of `s` that are parameters as their values; one bound to
/// NULL is no count. An expression has its parameters from the walk over
/// expressions.
pub(crate) fn bind(s: &mut SelectStatement, params: Params<'_>) -> Result<(), EngineError> {
    for (slot, label) in [(&mut s.limit, "LIMIT"), (&mut s.offset, "OFFSET")] {
        let Some(LimitExpr::Placeholder(n)) = *slot else {
            continue;
        };
        let v = params
            .get(usize::from(n).saturating_sub(1))
            .ok_or_else(|| {
                EngineError::Eval(EvalError::PlaceholderOutOfRange {
                    n,
                    bound: u16::try_from(params.len()).unwrap_or(u16::MAX),
                })
            })?;
        *slot = super::count_of(v, label)?;
    }
    Ok(())
}
