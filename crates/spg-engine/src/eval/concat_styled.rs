//! An operand of `||` rendered under the session's date and number style.

use spg_storage::Value;

/// A date, time, interval or float as text in `style`; any other value as
/// it is.
pub(super) fn styled(v: Value<'static>, style: &super::format::RenderStyle) -> Value<'static> {
    match &v {
        Value::Date(_)
        | Value::Timestamp(_)
        | Value::Interval { .. }
        | Value::Float(_)
        | Value::Real(_) => Value::text(super::values::value_to_text_styled(&v, style)),
        _ => v,
    }
}
