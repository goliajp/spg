//! An interval RANGE frame over MySQL's zero dates. MySQL adds the interval
//! to the row's date; from `0000-00-00` that is NULL, which it takes as later
//! than every date, and the edge of a frame never moves back from one row to
//! the next.

use super::{FrameRow, key_is_null, range_order_key_micros};
use crate::eval::EvalError;
use crate::zero_dates::{is_zero, unrepresentable};

/// The instant the interval edges of row `i`'s frame count from: its own, or
/// where an earlier row left them; `None` when they lie past every date.
pub(super) fn origin(
    i: usize,
    slice: &[FrameRow<'_>],
    asc: bool,
) -> Result<Option<i64>, EvalError> {
    let key = |r: &FrameRow<'_>| range_order_key_micros(&r.1).map(|(at, _)| at);
    let Some(zero) = slice.iter().find(|r| is_zero(&r.1[0].0)) else {
        return Ok(key(&slice[i]));
    };
    if !crate::mysql_div_zero::active() || crate::zero_dates::refuses() {
        return unrepresentable(&zero.1[0].0, None, None).map_or(Ok(None), Err);
    }
    // ascending, the zero dates come first and move the edges for the rest
    let mut earlier = slice[..=i].iter().rev();
    Ok(earlier
        .find(|r| !asc && !key_is_null(r) && !is_zero(&r.1[0].0))
        .and_then(key))
}
