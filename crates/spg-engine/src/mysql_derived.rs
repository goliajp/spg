//! A column a MySQL result reads from a derived table or a view that
//! computes it: MySQL gives it the type, length and NOT NULL of the
//! expression it reads (`select x from (select i + 0 x from t) d` is a BIGINT
//! of 12, NOT NULL as `i` is), as it gives the expression written outside.

use alloc::boxed::Box;
use alloc::string::String;

use spg_sql::ast::{
    CastTarget, ColumnName, Expr, Literal, SelectItem, SelectStatement, Statement, TableRef, UnOp,
};
use spg_storage::{ColumnSchema, DataType, MysqlBinary, MysqlOrigin};

use crate::mysql_dec_type::Num;

use crate::mysql_origins::{Ctx, DEPTH, from_items, shown};

/// The expression `c` reads, with the SELECT that computes it, when a
/// derived table or a view among the FROM items of `s` computes it, through
/// any that only pass a column on.
pub(crate) fn computed(
    c: &ColumnName,
    s: &SelectStatement,
    cx: &Ctx<'_>,
    depth: usize,
) -> Option<(Expr, SelectStatement)> {
    if depth > DEPTH {
        return None;
    }
    let items = from_items(s);
    let candidates = items
        .iter()
        .filter(|t| (c.qualifier.as_deref()).is_none_or(|q| shown(t).eq_ignore_ascii_case(q)));
    // the first FROM item with a column of the name is the one read
    for t in candidates {
        if let Read::Present(found) = held(c, t, cx, depth) {
            return *found;
        }
    }
    None
}

/// Whether a derived table or a view has a column of a name, and if so the
/// expression that computes it, when one does.
enum Read {
    Absent,
    Present(Box<Option<(Expr, SelectStatement)>>),
}

/// What `t` reads of column `c`, as [`computed`] answers it.
fn held(c: &ColumnName, t: &TableRef, cx: &Ctx<'_>, depth: usize) -> Read {
    let body = match &t.lateral_subquery {
        Some(sub) => (**sub).clone(),
        None => match cte_body(t, cx).or_else(|| view_body(&t.name, cx)) {
            Some(body) => body,
            None => return Read::Absent,
        },
    };
    let found = body.items.iter().find_map(|item| match item {
        SelectItem::Expr { expr, alias } => {
            let name = alias.as_deref().or(match expr {
                Expr::Column(col) => Some(col.name.as_str()),
                _ => None,
            });
            name.is_some_and(|n| n.eq_ignore_ascii_case(&c.name))
                .then_some(expr)
        }
        _ => None,
    });
    Read::Present(Box::new(match found {
        Some(Expr::Column(inner)) => computed(inner, &body, cx, depth + 1),
        Some(e) => Some((e.clone(), body.clone())),
        // a `*` passes the columns of its FROM items on
        None if (body.items.iter()).any(|i| !matches!(i, SelectItem::Expr { .. })) => {
            let mut bare = c.clone();
            bare.qualifier = None;
            computed(&bare, &body, cx, depth + 1)
        }
        None => return Read::Absent,
    }))
}

/// The body of the WITH query `t` names, its items named as the query names
/// its columns.
pub(crate) fn cte_body(t: &TableRef, cx: &Ctx<'_>) -> Option<SelectStatement> {
    if t.lateral_subquery.is_some() {
        return None;
    }
    let cte = cx
        .ctes
        .iter()
        .find(|c| c.name.eq_ignore_ascii_case(&t.name))?;
    let spg_sql::ast::CteBody::Select(body) = &cte.body else {
        return None;
    };
    let mut body = body.clone();
    for (item, name) in body.items.iter_mut().zip(&cte.column_overrides) {
        if let SelectItem::Expr { alias, .. } = item {
            *alias = Some(name.clone());
        }
    }
    Some(body)
}

/// The body of the view `name`, as a SELECT.
fn view_body(name: &str, cx: &Ctx<'_>) -> Option<SelectStatement> {
    let bare = spg_sql::namespace::bare_of(name);
    let view = cx.cat.view(name).or_else(|| cx.cat.view(bare))?;
    match spg_sql::parser::parse_statement_with(&view.body, cx.dialect).ok()? {
        Statement::Select(body) => Some(body),
        _ => None,
    }
}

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

/// Lengths MySQL gives by how a value is written: a DOUBLE literal
/// (`2.5e0`) is as long as its label (an alias hides it), the clock's TIME
/// (`curtime(3)`) is `hh:mm:ss` and its fraction, 8 or 12, where any other
/// TIME is 10 or 14.
pub(crate) fn written_len(expr: &Expr, c: &mut ColumnSchema) {
    match expr {
        Expr::Literal(spg_sql::ast::Literal::Float(_)) => {
            c.mysql_len = u32::try_from(c.name.chars().count()).ok();
        }
        Expr::FunctionCall { name, args, .. }
            if ["curtime", "current_time", "utc_time"]
                .iter()
                .any(|n| name.eq_ignore_ascii_case(n)) =>
        {
            let fsp = match args.first() {
                Some(Expr::Literal(spg_sql::ast::Literal::Integer(n))) => u32::try_from(*n).ok(),
                _ => Some(0),
            };
            c.mysql_len = fsp.map(|f| if f == 0 { 8 } else { 9 + f });
        }
        _ => {}
    }
}
