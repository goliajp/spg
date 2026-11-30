//! Which computed columns of a MySQL result MySQL marks NOT_NULL: an expression that cannot be NULL
//! when what it reads is not, read from the statement as MySQL does when it plans it. MySQL 9.7
//! decides per operator and function; the lists below are what it answers for each.

use alloc::vec::Vec;

use spg_sql::ast::{
    BinOp, CastTarget, ColumnName, Expr, JoinKind, Literal, SelectItem, SelectStatement, Statement,
    TableRef, UnOp,
};

use crate::mysql_origins::{Ctx, DEPTH, from_items, shown};

/// Not NULL when every argument is not: the rest may be NULL whatever
/// they read (`/` and `%` divide by zero, most string and date functions).
const STRICT: &[&str] = &[
    "abs",
    "length",
    "char_length",
    "character_length",
    "octet_length",
    "sign",
    "floor",
    "ceil",
    "ceiling",
    "round",
    "greatest",
    "least",
    "ascii",
    "bit_count",
    "unix_timestamp",
    "field",
    "locate",
    "instr",
    "crc32",
    "regexp_like",
];

/// Never NULL, whatever they read.
const NEVER: &[&str] = &[
    "count",
    "count_star",
    "isnull",
    "version",
    "connection_id",
    "pi",
    "rand",
    "now",
    "current_timestamp",
    "localtime",
    "localtimestamp",
    "sysdate",
    "curdate",
    "current_date",
    "curtime",
    "current_time",
    "utc_timestamp",
    "utc_date",
    "utc_time",
];

/// Whether `e` cannot be NULL, a column read being not NULL when `column` says so.
pub(crate) fn not_null(e: &Expr, column: &dyn Fn(&ColumnName) -> bool) -> bool {
    let nn = |e: &Expr| not_null(e, column);
    match e {
        Expr::Literal(l) => !matches!(l, Literal::Null),
        Expr::Column(c) => column(c),
        Expr::Unary { op, expr } => {
            matches!(op, UnOp::Neg | UnOp::Plus | UnOp::Not | UnOp::BitNot) && nn(expr)
        }
        // date arithmetic may overflow to NULL
        Expr::Binary { lhs, rhs, .. }
            if [lhs, rhs]
                .iter()
                .any(|e| matches!(***e, Expr::Literal(Literal::Interval { .. }))) =>
        {
            false
        }
        Expr::Binary { lhs, op, rhs } => match op {
            BinOp::IsDistinctFrom | BinOp::IsNotDistinctFrom => true,
            BinOp::Add
            | BinOp::Sub
            | BinOp::Mul
            | BinOp::Eq
            | BinOp::NotEq
            | BinOp::Lt
            | BinOp::LtEq
            | BinOp::Gt
            | BinOp::GtEq
            | BinOp::And
            | BinOp::Or
            | BinOp::LogicalXor
            | BinOp::BitOr
            | BinOp::BitAnd
            | BinOp::BitXor
            // MySQL's `<<` and `>>`, shifts
            | BinOp::InetContainedBy
            | BinOp::InetContains => nn(lhs) && nn(rhs),
            _ => false,
        },
        Expr::IsNull { .. } => true,
        Expr::InList { expr, list, .. } => nn(expr) && list.iter().all(nn),
        Expr::Like { expr, pattern, .. } => nn(expr) && nn(pattern),
        Expr::Cast { expr, target } => cast_keeps(target) && nn(expr),
        Expr::Case {
            branches,
            else_branch,
            ..
        } => else_branch.as_deref().is_some_and(nn) && branches.iter().all(|(_, then)| nn(then)),
        Expr::FunctionCall { name, args, .. } => {
            let name = name.to_ascii_lowercase();
            match name.as_str() {
                n if NEVER.contains(&n) => true,
                "coalesce" | "ifnull" => args.iter().any(nn),
                "if" => args.len() == 3 && nn(&args[1]) && nn(&args[2]),
                n if STRICT.contains(&n) => args.iter().all(nn),
                _ => false,
            }
        }
        _ => false,
    }
}

/// MySQL's BIGINT results, `CAST(x AS SIGNED)`, `CAST(x AS UNSIGNED)` and `~x`, the last two
/// UNSIGNED; and arithmetic (`+ - * DIV`), `ABS`, `MAX` and `MIN` over an UNSIGNED operand, which
/// stay UNSIGNED, a column being UNSIGNED when `column` says so.
pub(crate) fn unsigned(
    e: &Expr,
    column: &mut spg_storage::ColumnSchema,
    unsigned_column: &dyn Fn(&ColumnName) -> bool,
) {
    let unsigned = match e {
        Expr::Cast {
            target: CastTarget::Named(n),
            ..
        } if n == "signed" || n == "unsigned" => n == "unsigned",
        Expr::Unary {
            op: UnOp::BitNot, ..
        } => true,
        _ => return column.is_unsigned |= inherits_unsigned(e, unsigned_column),
    };
    column.ty = spg_storage::DataType::BigInt;
    column.is_unsigned = unsigned;
}

fn inherits_unsigned(e: &Expr, column: &dyn Fn(&ColumnName) -> bool) -> bool {
    let un = |e: &Expr| match e {
        Expr::Column(c) => column(c),
        e => inherits_unsigned(e, column),
    };
    match e {
        Expr::Binary {
            lhs,
            op: BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::IntDiv,
            rhs,
        } => un(lhs) || un(rhs),
        Expr::FunctionCall { name, args, .. }
            if ["abs", "max", "min"]
                .iter()
                .any(|n| name.eq_ignore_ascii_case(n)) =>
        {
            args.first().is_some_and(un)
        }
        _ => false,
    }
}

/// A cast to a number keeps a value not NULL; to a string or a date it may not.
fn cast_keeps(target: &CastTarget) -> bool {
    match target {
        CastTarget::Int | CastTarget::BigInt | CastTarget::Float => true,
        CastTarget::Named(n) => {
            let n = n.to_ascii_lowercase();
            ["signed", "unsigned", "decimal", "numeric"]
                .iter()
                .any(|t| n.starts_with(t))
        }
        _ => false,
    }
}

/// Whether column reference `c` in `s` cannot be NULL: a NOT NULL column of a table, or one a view
/// or derived table computes so, read from a FROM item no outer join pads with NULLs.
pub(crate) fn column_not_null(
    c: &ColumnName,
    s: &SelectStatement,
    cx: &Ctx<'_>,
    depth: usize,
) -> bool {
    let items = from_items(s);
    let padded = padded(s);
    (items.iter().zip(padded))
        .filter(|(t, _)| {
            c.qualifier
                .as_deref()
                .is_none_or(|q| shown(t).eq_ignore_ascii_case(q))
        })
        .find_map(|(t, padded)| Some(item_column_not_null(t, &c.name, cx, depth)? && !padded))
        .unwrap_or(false)
}

/// Per FROM item, whether an outer join pads it: a LEFT JOIN's table, the
/// items before a RIGHT JOIN, both sides of a FULL one.
fn padded(s: &SelectStatement) -> Vec<bool> {
    let mut out = Vec::new();
    if let Some(f) = &s.from {
        out.push(false);
        for j in &f.joins {
            match j.kind {
                JoinKind::Left => out.push(true),
                JoinKind::Right => {
                    out.iter_mut().for_each(|p| *p = true);
                    out.push(false);
                }
                JoinKind::FullOuter => {
                    out.iter_mut().for_each(|p| *p = true);
                    out.push(true);
                }
                _ => out.push(false),
            }
        }
    }
    out
}

/// Whether column `name` of FROM item `t` cannot be NULL; `None` when `t` has no such column.
fn item_column_not_null(t: &TableRef, name: &str, cx: &Ctx<'_>, depth: usize) -> Option<bool> {
    if depth > DEPTH {
        return Some(false);
    }
    if let Some(sub) = &t.lateral_subquery {
        return select_column_not_null(sub, name, cx, depth + 1);
    }
    let bare = spg_sql::namespace::bare_of(&t.name);
    if let Some(table) = cx.cat.get(&t.name).or_else(|| cx.cat.get(bare)) {
        let col = table
            .schema()
            .columns
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(name))?;
        return Some(!col.nullable);
    }
    let view = cx.cat.view(&t.name).or_else(|| cx.cat.view(bare))?;
    let Ok(Statement::Select(body)) = spg_sql::parser::parse_statement_with(&view.body, cx.dialect)
    else {
        return Some(false);
    };
    // a view's columns may be named apart from its body's: take the item at its place
    let names = crate::describe::describe_view_columns(cx.cat, &view.name);
    let at = names
        .iter()
        .position(|c| c.name.eq_ignore_ascii_case(name))?;
    match body.items.get(at) {
        Some(SelectItem::Expr { expr, .. }) if body.items.len() == names.len() => {
            let read = |c: &ColumnName| column_not_null(c, &body, cx, depth + 1);
            Some(not_null(expr, &read))
        }
        _ => select_column_not_null(&body, name, cx, depth + 1),
    }
}

/// Whether output column `name` of `s` cannot be NULL.
fn select_column_not_null(
    s: &SelectStatement,
    name: &str,
    cx: &Ctx<'_>,
    depth: usize,
) -> Option<bool> {
    if !s.unions.is_empty() {
        return Some(false);
    }
    for item in &s.items {
        match item {
            SelectItem::Expr { expr, alias } => {
                let named = alias.as_deref().or(match expr {
                    Expr::Column(c) => Some(c.name.as_str()),
                    _ => None,
                });
                if named.is_some_and(|n| n.eq_ignore_ascii_case(name)) {
                    let read = |c: &ColumnName| column_not_null(c, s, cx, depth);
                    return Some(not_null(expr, &read));
                }
            }
            SelectItem::Wildcard | SelectItem::QualifiedWildcard(_) => {
                let c = ColumnName::bare(name);
                let found = from_items(s)
                    .iter()
                    .any(|t| item_column_not_null(t, name, cx, depth).is_some());
                if found {
                    return Some(column_not_null(&c, s, cx, depth));
                }
            }
        }
    }
    None
}
