//! A scan's `Filter:` as PostgreSQL prints the planned expression: a string
//! constant compared with a column is a constant of the column's type
//! (`'2026-01-01'::date`), a varchar column is read as text, `LIKE` is
//! `~~`, an `IN` list is `= ANY` over an array, and a boolean column
//! compared with `true` is the column. Anything else prints as written.
//! An index scan's `Index Cond:` is the same with the indexed side first.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{BinOp, Expr, Literal};
use spg_storage::{ColumnSchema, DataType, Value};

use crate::Engine;

/// `e` as a `Filter:` over a relation of `cols`, parenthesised.
pub(crate) fn cond(engine: &Engine, cols: &[ColumnSchema], e: &Expr) -> String {
    let s = render(engine, cols, e);
    // a boolean column alone stands bare
    if s.starts_with('(') && s.ends_with(')') || cols.iter().any(|c| c.name == s) {
        s
    } else {
        alloc::format!("({s})")
    }
}

/// `e` as an `Index Cond:`: a comparison whose constant is written first
/// is commuted, as PostgreSQL plans it (`5 < n` is `n > 5`).
pub(crate) fn index_cond(engine: &Engine, cols: &[ColumnSchema], e: &Expr) -> String {
    cond(engine, cols, &key_first(e))
}

fn key_first(e: &Expr) -> Expr {
    let Expr::Binary { lhs, op, rhs } = e else {
        return e.clone();
    };
    if matches!(op, BinOp::And | BinOp::Or) {
        let (lhs, rhs) = (key_first(lhs).into(), key_first(rhs).into());
        return Expr::Binary { lhs, op: *op, rhs };
    }
    let commuted = match op {
        BinOp::Lt => BinOp::Gt,
        BinOp::Gt => BinOp::Lt,
        BinOp::LtEq => BinOp::GtEq,
        BinOp::GtEq => BinOp::LtEq,
        BinOp::Eq | BinOp::NotEq => *op,
        _ => return e.clone(),
    };
    match (lhs.as_ref(), rhs.as_ref()) {
        (Expr::Literal(_), r) if !matches!(r, Expr::Literal(_)) => Expr::Binary {
            lhs: rhs.clone(),
            op: commuted,
            rhs: lhs.clone(),
        },
        _ => e.clone(),
    }
}

fn render(engine: &Engine, cols: &[ColumnSchema], e: &Expr) -> String {
    let column = |e: &Expr| match e {
        Expr::Column(c) if c.qualifier.is_none() => cols.iter().find(|col| col.name == c.name),
        _ => None,
    };
    let string = string_lit;
    match e {
        Expr::Binary {
            lhs,
            op: op @ (BinOp::And | BinOp::Or),
            rhs,
        } => {
            let word = if *op == BinOp::And { " AND " } else { " OR " };
            let mut parts = Vec::new();
            flatten(e, *op, &mut parts);
            let _ = (lhs, rhs);
            let shown: Vec<String> = parts.iter().map(|p| cond(engine, cols, p)).collect();
            alloc::format!("({})", shown.join(word))
        }
        // a boolean column compared with a constant is the column
        Expr::Binary {
            lhs,
            op: BinOp::Eq,
            rhs,
        } if column(lhs).is_some_and(|c| c.ty == DataType::Bool)
            && matches!(rhs.as_ref(), Expr::Literal(Literal::Bool(_))) =>
        {
            let name = &column(lhs).map(|c| c.name.clone()).unwrap_or_default();
            match rhs.as_ref() {
                Expr::Literal(Literal::Bool(true)) => name.clone(),
                _ => alloc::format!("(NOT {name})"),
            }
        }
        Expr::Binary { lhs, op, rhs } if comparison(*op).is_some() => {
            // an expression's constant takes the expression's type too
            let typed = |e: &Expr| crate::describe::describe_expr_type(e, cols);
            let sides =
                match (column(lhs), column(rhs), written(lhs), written(rhs)) {
                    (Some(c), _, _, Some(s)) => Some((side(c), constant(engine, c.ty, s), false)),
                    (_, Some(c), Some(s), _) => Some((side(c), constant(engine, c.ty, s), true)),
                    (None, _, None, Some(s)) => typed(lhs)
                        .map(|ty| (alloc::format!("{lhs}"), constant(engine, ty, s), false)),
                    (_, None, Some(s), None) => typed(rhs)
                        .map(|ty| (alloc::format!("{rhs}"), constant(engine, ty, s), true)),
                    _ => None,
                };
            match (sides, comparison(*op)) {
                (Some((col, Some(lit), swapped)), Some(sym)) => {
                    let (l, r) = if swapped { (lit, col) } else { (col, lit) };
                    alloc::format!("({l} {sym} {r})")
                }
                _ => alloc::format!("{e}"),
            }
        }
        Expr::Like {
            expr,
            pattern,
            negated,
            case_insensitive,
        } => match (column(expr), string(pattern)) {
            (Some(c), Some(p)) if is_text(c.ty) => {
                let op = match (*negated, *case_insensitive) {
                    (false, false) => "~~",
                    (true, false) => "!~~",
                    (false, true) => "~~*",
                    (true, true) => "!~~*",
                };
                alloc::format!("({} {op} {}::text)", side(c), quote(p))
            }
            _ => alloc::format!("{e}"),
        },
        Expr::InList {
            expr,
            list,
            negated,
        } => {
            let elems: Option<Vec<String>> = list.iter().map(|x| element(x)).collect();
            match (column(expr), elems) {
                (Some(c), Some(elems)) if type_name(c.ty).is_some() => {
                    let ty = type_name(c.ty).unwrap_or_default();
                    let (op, quant) = if *negated {
                        ("<>", "ALL")
                    } else {
                        ("=", "ANY")
                    };
                    let array = quote(&alloc::format!("{{{}}}", elems.join(",")));
                    alloc::format!("({} {op} {quant} ({array}::{ty}[]))", side(c))
                }
                _ => alloc::format!("{e}"),
            }
        }
        _ => alloc::format!("{e}"),
    }
}

fn flatten<'e>(e: &'e Expr, op: BinOp, out: &mut Vec<&'e Expr>) {
    match e {
        Expr::Binary { lhs, op: o, rhs } if *o == op => {
            flatten(lhs, op, out);
            flatten(rhs, op, out);
        }
        other => out.push(other),
    }
}

fn comparison(op: BinOp) -> Option<&'static str> {
    Some(match op {
        BinOp::Eq => "=",
        BinOp::NotEq => "<>",
        BinOp::Lt => "<",
        BinOp::LtEq => "<=",
        BinOp::Gt => ">",
        BinOp::GtEq => ">=",
        BinOp::JsonContains => "@>",
        BinOp::JsonContainedBy => "<@",
        _ => return None,
    })
}

/// A column as an operand: a varchar one is read as text.
fn side(c: &ColumnSchema) -> String {
    match c.ty {
        DataType::Varchar(_) => alloc::format!("({})::text", c.name),
        _ => c.name.clone(),
    }
}

fn is_text(ty: DataType) -> bool {
    matches!(ty, DataType::Text | DataType::Varchar(_))
}

/// The name a typed constant is cast to; none for a type not handled here.
fn type_name(ty: DataType) -> Option<&'static str> {
    Some(match ty {
        DataType::Text | DataType::Varchar(_) => "text",
        DataType::Char(_) => "bpchar",
        DataType::Date => "date",
        DataType::Timestamp => "timestamp without time zone",
        DataType::Timestamptz => "timestamp with time zone",
        DataType::Uuid => "uuid",
        DataType::Bytes => "bytea",
        DataType::Jsonb => "jsonb",
        DataType::Int => "integer",
        DataType::BigInt => "bigint",
        DataType::SmallInt => "smallint",
        _ => return None,
    })
}

/// `s` as a constant of `ty`: a number bare, anything else in the type's
/// own output form and cast to it.
fn constant(engine: &Engine, ty: DataType, s: &str) -> Option<String> {
    // an untyped constant meets a char(n) column as a bpchar of no length
    let as_ty = match ty {
        DataType::Char(_) => DataType::Char(0),
        other => other,
    };
    let v = crate::conversions::coerce_value(Value::text(s), as_ty, "", 0).ok()?;
    if matches!(
        ty,
        DataType::Int | DataType::BigInt | DataType::SmallInt | DataType::Numeric { .. }
    ) {
        return Some(crate::eval::value_to_text(&v));
    }
    let text = match (&v, ty) {
        (Value::Timestamp(t), DataType::Timestamptz) => {
            crate::eval::format_timestamptz_at(*t, engine.session_tz_offset_at(*t))
        }
        _ => crate::eval::value_to_text(&v),
    };
    Some(alloc::format!("{}::{}", quote(&text), type_name(ty)?))
}

/// An `IN` list element as an array element; none for anything but a
/// plain literal.
fn element(e: &Expr) -> Option<String> {
    match e {
        Expr::Literal(Literal::Integer(n)) => Some(alloc::format!("{n}")),
        _ => string_lit(e).map(String::from),
    }
}

fn quote(s: &str) -> String {
    alloc::format!("'{}'", s.replace('\'', "''"))
}

/// A constant's text: a quoted literal's, or one a cast already folded
/// into a date or a timestamp (`'2026-01-02'::date`), which prints the same.
fn written(e: &Expr) -> Option<&str> {
    match e {
        Expr::Literal(
            Literal::Date { text, .. }
            | Literal::Timestamp { text, .. }
            | Literal::TimestampTz { text, .. },
        ) => Some(text.as_str()),
        _ => string_lit(e),
    }
}

/// A string constant, bare or folded with its type kept (`'x'::text`).
fn string_lit(e: &Expr) -> Option<&str> {
    match e {
        Expr::Literal(Literal::String(s)) => Some(s.as_str()),
        Expr::Cast { expr, .. } if crate::constfold::kept_type(e).is_some() => string_lit(expr),
        _ => None,
    }
}
