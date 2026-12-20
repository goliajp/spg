//! The column a bare `CAST(x AS DATETIME)` or `CAST(x AS TIME)` makes.

use spg_sql::ast::{Expr, SelectStatement};
use spg_storage::{ColumnSchema, DataType, Row, Value};

use super::placed;
use crate::eval::cast_fsp::{CastFsp, cast_target_fsp};

/// Gives such a column of `select` no digits of a second, as MySQL declares
/// it. One that a row gave a fraction keeps its digits undeclared, and so
/// does a UNION's, whose other branches may declare some.
pub(super) fn whole_seconds(
    select: &SelectStatement,
    made: &mut [ColumnSchema],
    rows: &[Row<'static>],
) {
    let placed_in = crate::mysql_derived::with_queries::read_in_place(select);
    let select = placed_in.as_ref().unwrap_or(select);
    if !select.unions.is_empty() {
        return;
    }
    for (at, expr) in placed(&select.items, made.len()) {
        let column = &mut made[at];
        let bare = matches!(
            expr,
            Expr::Cast { target, .. } if matches!(cast_target_fsp(target), CastFsp::Bare)
        );
        if bare
            && column.mysql_fsp.is_none()
            && matches!(column.ty, DataType::Timestamp | DataType::Time)
            && rows.iter().all(|row| is_whole(&row.values[at]))
        {
            column.mysql_fsp = Some(0);
        }
    }
}

fn is_whole(v: &Value<'_>) -> bool {
    !matches!(v, Value::Timestamp(us) | Value::Time(us) if us % 1_000_000 != 0)
}
