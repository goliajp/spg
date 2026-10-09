//! A scan's `Filter:` as PostgreSQL prints the planned expression: a string
//! constant compared with a column is a constant of the column's type
//! (`'2026-01-01'::date`), a varchar column is read as text, `LIKE` is
//! `~~`, an `IN` list is `= ANY` over an array, and a boolean column
//! compared with `true` is the column. Anything else prints as written.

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
            let sides = match (column(lhs), column(rhs), string(lhs), string(rhs)) {
                (Some(c), _, _, Some(s)) => Some((side(c), constant(engine, c.ty, s), false)),
                (_, Some(c), Some(s), _) => Some((side(c), constant(engine, c.ty, s), true)),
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
        Expr::Literal(Literal::String(s)) => Some(s.clone()),
        Expr::Literal(Literal::Integer(n)) => Some(alloc::format!("{n}")),
        _ => None,
    }
}

fn quote(s: &str) -> String {
    alloc::format!("'{}'", s.replace('\'', "''"))
}

fn string_lit(e: &Expr) -> Option<&str> {
    match e {
        Expr::Literal(Literal::String(s)) => Some(s.as_str()),
        _ => None,
    }
}
