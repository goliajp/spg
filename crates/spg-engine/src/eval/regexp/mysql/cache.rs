//! The patterns a statement compiled. A MySQL regexp call compiles its
//! pattern for each row it runs on, and the case fold then expands every
//! letter and class; a pattern the rows repeat, a literal above all, is
//! built once and shared.

use alloc::string::String;
use alloc::sync::Arc;

use super::Built;
use crate::eval::{EvalContext, EvalError};

/// What a match type asks for: ignore case, `^` and `$` at lines, `.`
/// matching a newline, only `\n` ending a line.
pub(super) type Mode = (bool, bool, bool, bool);

/// The patterns kept for one statement, the oldest dropped first.
const KEPT: usize = 8;

#[derive(Clone)]
pub(crate) struct Compiled {
    pattern: String,
    mode: Mode,
    built: Arc<Built>,
}

/// `pattern` under `mode`, compiled once per statement, with the names of
/// its groups.
pub(super) fn compiled(
    pattern: &str,
    mode: Mode,
    ctx: &EvalContext<'_>,
) -> Result<Arc<Built>, EvalError> {
    let kept = ctx.mysql_patterns.borrow();
    if let Some(c) = kept.iter().find(|c| c.mode == mode && c.pattern == pattern) {
        return Ok(Arc::clone(&c.built));
    }
    drop(kept);
    let built = Arc::new(super::build(pattern, mode)?);
    let mut kept = ctx.mysql_patterns.borrow_mut();
    if kept.len() == KEPT {
        kept.remove(0);
    }
    kept.push(Compiled {
        pattern: pattern.into(),
        mode,
        built: Arc::clone(&built),
    });
    Ok(built)
}
