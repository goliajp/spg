//! MySQL metadata for result columns.

use spg_sql::ast::{CastTarget, ColumnName, Expr, Literal, SelectItem, SelectStatement, UnOp};
use spg_sql::lexer::Dialect;
use spg_storage::{ColumnSchema, DataType, MysqlBinary};

use super::{Ctx, Num, computed_column, num_of};

pub(crate) fn column(
    expr: &Expr,
    select: &SelectStatement,
    cx: &Ctx<'_>,
    c: &mut ColumnSchema,
    direct: bool,
) {
    computed_column(expr, select, cx, c);
    // a scalar subquery is the string its one item is, NULL where it has no row
    let scalar = scalar_item(expr);
    let (call, read) = scalar.unwrap_or((expr, select));
    if let Expr::FunctionCall { name, args, .. } = call
        && let Some(wire) = super::regexp_shape::of_item(name, args, read, cx, |s| s.wire())
    {
        c.ty = if wire.binary {
            DataType::Bytes
        } else {
            DataType::Text
        };
        (c.mysql_len, c.mysql_binary) = (Some(wire.length), None);
        c.nullable = !wire.not_null || scalar.is_some();
        c.result_kind = spg_storage::ResultKind::MysqlString(wire.code);
        return;
    }
    if direct && crate::mysql_int_type::is_truth(expr) {
        // a truth value is a one-digit BIGINT whatever it compares, NULL included
        c.ty = DataType::Bool;
        c.mysql_len = Some(1);
    }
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

/// The one item a scalar subquery computes, with the subquery.
fn scalar_item(expr: &Expr) -> Option<(&Expr, &SelectStatement)> {
    let Expr::ScalarSubquery(s) = expr else {
        return None;
    };
    match s.items.as_slice() {
        [SelectItem::Expr { expr, .. }] if s.unions.is_empty() => Some((expr, s)),
        _ => None,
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

/// The first token of item `i` of `s`'s list as written, when one is a hex
/// or bit literal, whose flags depend on its spelling; else none.
pub(crate) fn literal_texts<'a>(
    s: &SelectStatement,
    sql: &'a str,
    dialect: Dialect,
) -> impl Fn(usize) -> Option<&'a str> {
    let bytes = crate::mysql_number_reads::bytes::is_literal;
    let literal = |i: &SelectItem| matches!(i, SelectItem::Expr { expr, .. } if bytes(expr));
    let texts = (s.items.iter().any(literal))
        .then(|| spg_sql::mysql_labels::mysql_select_item_leads(sql, dialect))
        .flatten()
        .filter(|t| t.len() == s.items.len())
        .unwrap_or_default();
    move |i| texts.get(i).copied()
}

/// A hex or bit literal, `X'61'`, `0x61` or `b'1'`, whose token is `text`:
/// a VARBINARY as long as its bytes, which MySQL flags UNSIGNED for a hex one.
fn binary_literal(expr: &Expr, text: &str, c: &mut ColumnSchema) {
    let Expr::Cast {
        expr: inner,
        target: CastTarget::Named(n),
    } = expr
    else {
        return;
    };
    let Expr::Literal(Literal::String(s)) = &**inner else {
        return;
    };
    let Some(hex) = s.strip_prefix("\\x").filter(|_| n == "bytea") else {
        return;
    };
    let Ok(len) = u32::try_from(hex.len() / 2) else {
        return;
    };
    let bits = text.starts_with(['b', 'B']) || text.starts_with("0b");
    c.mysql_binary = Some(MysqlBinary { len, fixed: false });
    c.is_unsigned = !bits;
}

/// Lengths MySQL gives by how a value is written, a hex or bit literal's
/// among them (`text` is the item's first token as written): a DOUBLE literal
/// (`2.5e0`) is as long as its label (an alias hides it), the clock's TIME
/// (`curtime(3)`) is `hh:mm:ss` and its fraction, 8 or 12, where any other
/// TIME is 10 or 14.
pub(crate) fn written_len(expr: &Expr, text: Option<&str>, c: &mut ColumnSchema) {
    if let Some(text) = text {
        binary_literal(expr, text, c);
    }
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
