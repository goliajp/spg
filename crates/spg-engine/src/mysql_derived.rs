//! A column a MySQL result reads from a derived table or a view that
//! computes it: MySQL gives it the type, length and NOT NULL of the
//! expression it reads (`select x from (select i + 0 x from t) d` is a BIGINT
//! of 12, NOT NULL as `i` is), as it gives the expression written outside.

pub(crate) mod regexp_shape;
pub(crate) mod result;
mod trace;
pub(crate) mod with_queries;

pub(crate) use trace::{Branch, Source, computed, named, trace};

use alloc::boxed::Box;
use alloc::string::String;

use spg_sql::ast::{CastTarget, ColumnName, Expr, Literal, SelectStatement, TableRef, UnOp};
use spg_storage::{ColumnSchema, DataType, MysqlBinary, MysqlOrigin};

use crate::mysql_dec_type::Num;

use crate::mysql_origins::{Ctx, from_items};

/// The MySQL type, length and NOT NULL of `expr`, computed in `s`, given to `c`.
pub(crate) fn computed_column(
    expr: &Expr,
    s: &SelectStatement,
    cx: &Ctx<'_>,
    c: &mut ColumnSchema,
) {
    let items = from_items(s);
    let read = |n: &ColumnName| crate::mysql_not_null::column_not_null(n, s, cx, 0);
    let num_column = |n: &ColumnName| {
        let o = crate::mysql_origins::column(n, &items, cx, 0)?;
        let unsigned = o.flags & crate::mysql_origins::UNSIGNED != 0;
        crate::mysql_dec_type::Num::column(o.int_width, o.decimal, unsigned)
    };
    let int_column = |n: &ColumnName| match num_column(n)? {
        crate::mysql_dec_type::Num::Int(i) => Some(i),
        crate::mysql_dec_type::Num::Dec { .. } => None,
    };
    // a computed column is NOT NULL when MySQL finds it cannot be NULL
    c.nullable = !crate::mysql_not_null::not_null(expr, &read);
    if let Expr::FunctionCall { name, args, .. } = expr
        && name.eq_ignore_ascii_case("unix_timestamp")
        && let [arg] = args.as_slice()
    {
        let cols = source_columns(s, cx);
        let scale = crate::eval::mysql_unix_timestamp::result_scale(arg, &cols);
        if scale > 0 {
            c.ty = DataType::Numeric {
                precision: 11 + scale,
                scale: scale as i16,
            };
            c.mysql_len = Some(13 + u32::from(scale));
            c.mysql_pad_scale = Some(scale);
            return;
        }
    }
    if crate::eval::mysql_compound_interval::is_date_arithmetic(expr)
        && let Some((ty, fsp)) =
            crate::eval::mysql_compound_interval::time_result(expr, &source_columns(s, cx))
    {
        c.ty = ty;
        c.mysql_fsp = Some(fsp);
        c.nullable = true;
        c.mysql_origin
            .get_or_insert_with(|| Box::new(MysqlOrigin::default()));
        return;
    }
    if let Expr::Unary {
        op: UnOp::BitNot,
        expr: operand,
    } = expr
        && c.ty == DataType::Bytes
        && !crate::mysql_number_reads::bytes::is_literal(operand)
    {
        c.mysql_binary = Some(MysqlBinary {
            len: binary_width(operand, s, cx).unwrap_or(65_535),
            fixed: false,
        });
        return;
    }
    keep_int_type(c, kept(expr, &items, cx).as_ref());
    crate::mysql_int_type::apply(expr, c, &int_column);
    crate::mysql_dec_type::apply(expr, c, &num_column);
    crate::mysql_window_type::apply(expr, c, &int_column, &num_column);
    // a grouped query reads MAX and MIN of a column back from a temporary
    // table, whose column keeps the source's NO_DEFAULT_VALUE and ZEROFILL
    let no_default = crate::mysql_origins::NO_DEFAULT_VALUE;
    if grouped(s)
        && matches!(expr, Expr::FunctionCall { .. })
        && let Some(o) = kept(expr, &items, cx)
        && (o.flags & no_default != 0 || o.zerofill.is_some())
    {
        c.mysql_origin = Some(Box::new(MysqlOrigin {
            db: String::new(),
            table: String::new(),
            org_table: String::new(),
            org_name: c.name.clone(),
            flags: o.flags & no_default,
            int_width: None,
            decimal: None,
            members: None,
            zerofill: o.zerofill,
        }));
    }
}

fn binary_width(e: &Expr, s: &SelectStatement, cx: &Ctx<'_>) -> Option<u32> {
    match e {
        Expr::Column(name) => {
            let cols = source_columns(s, cx);
            let column = crate::describe::columns::column(&cols, name)?;
            column
                .mysql_binary
                .map(|b| b.len)
                .or(column.mysql_len)
                .or_else(|| {
                    column
                        .mysql
                        .as_deref()?
                        .size
                        .map(|size| size.limit() as u32)
                })
        }
        Expr::Unary {
            op: UnOp::BitNot,
            expr,
        } => binary_width(expr, s, cx),
        Expr::Cast {
            expr,
            target: CastTarget::Named(name),
        } => {
            if let Some((_, width)) = name.split_once('(') {
                return width.trim_end_matches(')').trim().parse().ok();
            }
            if let Expr::Literal(Literal::String(text)) = expr.as_ref() {
                return u32::try_from(text.len()).ok();
            }
            None
        }
        _ => None,
    }
}

pub(crate) fn source_columns<'a>(
    s: &SelectStatement,
    cx: &Ctx<'a>,
) -> alloc::borrow::Cow<'a, [ColumnSchema]> {
    crate::describe::columns::in_scope(s, cx.cat, &[], &|t| {
        crate::describe::relation_columns(
            t,
            cx.cat,
            crate::describe_sample::Typing::Static,
            cx.ctes,
            0,
        )
        .unwrap_or_default()
    })
}

/// `expr`'s MySQL number type, computed in `s`; `None` for no number MySQL types here.
pub(crate) fn num_of(expr: &Expr, s: &SelectStatement, cx: &Ctx<'_>) -> Option<Num> {
    let items = from_items(s);
    let num_column = |n: &ColumnName| {
        let o = crate::mysql_origins::column(n, &items, cx, 0)?;
        let unsigned = o.flags & crate::mysql_origins::UNSIGNED != 0;
        Num::column(o.int_width, o.decimal, unsigned)
    };
    crate::mysql_dec_type::of(expr, &num_column)
}

/// Whether `s` groups its rows.
pub(crate) fn grouped(s: &SelectStatement) -> bool {
    s.group_by.as_ref().is_some_and(|g| !g.is_empty())
}

/// The source column whose integer type `MAX`, `MIN` and a scalar subquery keep.
pub(crate) fn kept(e: &Expr, items: &[&TableRef], cx: &Ctx<'_>) -> Option<MysqlOrigin> {
    match e {
        Expr::FunctionCall { name, args, .. }
            if name.eq_ignore_ascii_case("max") || name.eq_ignore_ascii_case("min") =>
        {
            match args.first()? {
                Expr::Column(c) => crate::mysql_origins::column(c, items, cx, 0),
                _ => None,
            }
        }
        Expr::ScalarSubquery(s) => {
            crate::mysql_origins::of_select(s, cx, 1)?
                .into_iter()
                .next()?
                .1
        }
        _ => None,
    }
}

/// MySQL's integer type of a column read from an integer column: its width and UNSIGNED.
pub(crate) fn keep_int_type(c: &mut ColumnSchema, o: Option<&MysqlOrigin>) {
    if let Some(o) = o.filter(|o| o.int_width.is_some()) {
        c.mysql_int_width = o.int_width;
        c.is_unsigned |= o.flags & crate::mysql_origins::UNSIGNED != 0;
    }
}
