//! A MySQL UNION's columns, as MySQL 9.7 types them. A number or a date
//! beside a string is read as a string (`select i union select 'abc'`); numbers merge
//! as COALESCE merges them, a DECIMAL to the widest integer part and scale of
//! its branches, printed at that scale (`3` beside `1.50` is `3.00`), an
//! integer to the wider type and the longest branch, a DOUBLE at 23. It is
//! NOT NULL when every branch is.

use alloc::vec::Vec;

use spg_sql::ast::{Expr, Literal, SelectItem, SelectStatement};
use spg_storage::{ColumnSchema, DataType, Row, Value};

use crate::mysql_dec_type::Num;
use crate::mysql_origins::Ctx;

/// Whether a type is MySQL's string; an untyped literal describes as text.
fn string(ty: DataType) -> bool {
    matches!(
        ty,
        DataType::Text | DataType::Varchar(_) | DataType::Char(_)
    )
}

/// Column `i` of both branches as text when one is a string and the other
/// is not; whether it was.
pub(crate) fn to_text(
    col: &mut ColumnSchema,
    rows: &mut [Row<'static>],
    peer: &mut [Row<'static>],
    i: usize,
    head: DataType,
    other: DataType,
) -> bool {
    if string(head) == string(other) {
        return false;
    }
    for row in rows.iter_mut().chain(peer.iter_mut()) {
        if let Some(v) = row.values.get_mut(i)
            && !v.is_null()
        {
            // MySQL's TRUE is the number 1
            let text = match &*v {
                Value::Bool(b) => alloc::string::String::from(if *b { "1" } else { "0" }),
                other => crate::eval::value_to_text(other),
            };
            *v = Value::text(text);
        }
    }
    col.ty = DataType::Text;
    true
}

/// Each number column of `s`, a UNION, given the type its branches merge to.
pub(crate) fn fill(columns: &mut [ColumnSchema], s: &SelectStatement, cx: &Ctx<'_>) {
    let branches: Vec<&SelectStatement> = core::iter::once(s)
        .chain(s.unions.iter().map(|(_, b)| b))
        .collect();
    for (at, c) in columns.iter_mut().enumerate() {
        let mut not_null = true;
        for b in &branches {
            let Some(SelectItem::Expr { expr, .. }) = b.items.get(at) else {
                return;
            };
            let read =
                |n: &spg_sql::ast::ColumnName| crate::mysql_not_null::column_not_null(n, b, cx, 0);
            not_null &= crate::mysql_not_null::not_null(expr, &read);
        }
        c.nullable = !not_null;
        if c.ty == DataType::Float {
            c.mysql_len = Some(23);
            continue;
        }
        let (mut merged, mut len) = (None::<Num>, 0);
        for b in &branches {
            let Some(SelectItem::Expr { expr, .. }) = b.items.get(at) else {
                return;
            };
            if matches!(expr, Expr::Literal(Literal::Null)) {
                continue;
            }
            let Some(n) = crate::mysql_derived::num_of(expr, b, cx) else {
                merged = None;
                break;
            };
            if let Num::Int(i) = n {
                len = len.max(i.len());
            }
            merged = Some(merged.map_or(n, |m| crate::mysql_dec_type::merge(m, n)));
        }
        match merged {
            Some(Num::Int(i)) => {
                crate::mysql_int_type::set(c, i);
                c.mysql_len = Some(len);
            }
            Some(Num::Dec { prec, scale, .. }) => {
                c.ty = DataType::Numeric {
                    precision: u16::try_from(prec).unwrap_or(65),
                    scale: i16::try_from(scale).unwrap_or(30),
                };
                c.mysql_pad_scale = u16::try_from(scale).ok();
                (c.mysql_int_width, c.is_unsigned) = (None, false);
            }
            None => {}
        }
    }
}
