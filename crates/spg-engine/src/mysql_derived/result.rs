//! MySQL metadata for result columns.

use spg_sql::ast::{ColumnName, Expr, Literal, SelectStatement, UnOp};
use spg_storage::{ColumnSchema, DataType};

use super::{Ctx, Num, computed_column, num_of};

pub(crate) fn column(
    expr: &Expr,
    select: &SelectStatement,
    cx: &Ctx<'_>,
    c: &mut ColumnSchema,
    direct: bool,
) {
    computed_column(expr, select, cx, c);
    let Expr::FunctionCall { name, args, .. } = negated_regexp_like(expr).unwrap_or(expr) else {
        return;
    };
    let regexp_len = if name.eq_ignore_ascii_case("regexp_instr") {
        Some(21)
    } else if name.eq_ignore_ascii_case("regexp_like") {
        Some(1)
    } else {
        None
    };
    if let Some(len) = regexp_len {
        c.ty = DataType::BigInt;
        c.mysql_len = Some(len);
        if direct {
            let read =
                |column: &ColumnName| crate::mysql_not_null::column_not_null(column, select, cx, 0);
            c.nullable = args
                .iter()
                .any(|arg| !crate::mysql_not_null::not_null(arg, &read));
        }
    } else if name.eq_ignore_ascii_case("round")
        && c.mysql_int_width.is_some()
        && let Some(arg) = args.first()
        && let Some(Num::Int(int)) = num_of(arg, select, cx)
    {
        // ROUND reserves 21 characters for signed and unsigned integer results
        c.is_unsigned = int.is_unsigned();
    }
}

/// The regexp_like call under one or more NOTs: NOT REGEXP keeps its
/// one-digit integer
fn negated_regexp_like(expr: &Expr) -> Option<&Expr> {
    let Expr::Unary {
        op: UnOp::Not,
        expr: operand,
    } = expr
    else {
        return None;
    };
    let mut e = &**operand;
    while let Expr::Unary {
        op: UnOp::Not,
        expr: operand,
    } = e
    {
        e = operand;
    }
    let like =
        matches!(e, Expr::FunctionCall { name, .. } if name.eq_ignore_ascii_case("regexp_like"));
    like.then_some(e)
}

/// Lengths MySQL gives by how a value is written: a DOUBLE literal
/// (`2.5e0`) is as long as its label (an alias hides it), the clock's TIME
/// (`curtime(3)`) is `hh:mm:ss` and its fraction, 8 or 12, where any other
/// TIME is 10 or 14.
pub(crate) fn written_len(expr: &Expr, c: &mut ColumnSchema) {
    match expr {
        Expr::Literal(Literal::Float(_)) => {
            c.mysql_len = u32::try_from(c.name.chars().count()).ok();
        }
        Expr::FunctionCall { name, args, .. }
            if ["curtime", "current_time", "utc_time"]
                .iter()
                .any(|n| name.eq_ignore_ascii_case(n)) =>
        {
            let fsp = match args.first() {
                Some(Expr::Literal(Literal::Integer(n))) => u32::try_from(*n).ok(),
                _ => Some(0),
            };
            c.mysql_len = fsp.map(|f| if f == 0 { 8 } else { 9 + f });
        }
        _ => {}
    }
}
