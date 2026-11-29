//! An expression written as MySQL 9.7 writes one back in SHOW CREATE TABLE
//! and `information_schema.check_constraints`: every operation in its own
//! parentheses, columns in backquotes, a string with its character set
//! (`_utf8mb4'x'`), keywords in lower case, list items without a space
//! (`in (1,2)`), `NOT` of a comparison turned into the opposite
//! comparison, and REGEXP as `regexp_like(…)`.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

use spg_sql::ast::{BinOp, Expr, Literal, UnOp};
use spg_storage::ColumnSchema;

/// `e` as MySQL writes it.
pub(crate) fn render(e: &Expr, cols: &[ColumnSchema]) -> String {
    let mut out = String::new();
    write_expr(&mut out, e, cols);
    out
}

fn list(out: &mut String, items: &[Expr], cols: &[ColumnSchema]) {
    for (i, e) in items.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        write_expr(out, e, cols);
    }
}

fn string(out: &mut String, s: &str) {
    out.push_str("_utf8mb4'");
    for c in s.chars() {
        match c {
            '\'' => out.push_str("\\'"),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('\'');
}

fn literal(out: &mut String, l: &Literal) {
    match l {
        Literal::String(s) => string(out, s),
        Literal::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Literal::Null => out.push_str("NULL"),
        other => {
            let _ = write!(out, "{}", Expr::Literal(other.clone()));
        }
    }
}

fn op_text(op: BinOp) -> Option<&'static str> {
    Some(match op {
        BinOp::Or => "or",
        BinOp::And => "and",
        BinOp::LogicalXor => "xor",
        BinOp::Eq => "=",
        BinOp::NotEq => "<>",
        BinOp::IsNotDistinctFrom => "<=>",
        BinOp::Lt => "<",
        BinOp::LtEq => "<=",
        BinOp::Gt => ">",
        BinOp::GtEq => ">=",
        BinOp::Add => "+",
        BinOp::Sub => "-",
        BinOp::Mul => "*",
        BinOp::Div => "/",
        BinOp::Mod => "%",
        BinOp::IntDiv => "DIV",
        BinOp::BitOr => "|",
        BinOp::BitAnd => "&",
        BinOp::BitXor => "^",
        _ => return None,
    })
}

/// The comparison `NOT (a op b)` is, as MySQL rewrites it.
fn negated(op: BinOp) -> Option<BinOp> {
    Some(match op {
        BinOp::Eq => BinOp::NotEq,
        BinOp::NotEq => BinOp::Eq,
        BinOp::Lt => BinOp::GtEq,
        BinOp::GtEq => BinOp::Lt,
        BinOp::Gt => BinOp::LtEq,
        BinOp::LtEq => BinOp::Gt,
        _ => return None,
    })
}

fn binary(out: &mut String, lhs: &Expr, op: &str, rhs: &Expr, cols: &[ColumnSchema]) {
    out.push('(');
    write_expr(out, lhs, cols);
    let _ = write!(out, " {op} ");
    write_expr(out, rhs, cols);
    out.push(')');
}

fn regexp(out: &mut String, subject: &Expr, pattern: &Expr, cols: &[ColumnSchema]) {
    out.push_str("regexp_like(");
    list(out, &[subject.clone(), pattern.clone()], cols);
    out.push(')');
}

fn not(out: &mut String, inner: &Expr, cols: &[ColumnSchema]) {
    match inner {
        Expr::Binary { lhs, op, rhs } if negated(*op).is_some() => {
            let flipped = negated(*op).and_then(op_text).unwrap_or("<>");
            binary(out, lhs, flipped, rhs, cols);
        }
        other => {
            out.push_str("(not(");
            write_expr(out, other, cols);
            out.push_str("))");
        }
    }
}

fn write_expr(out: &mut String, e: &Expr, cols: &[ColumnSchema]) {
    match e {
        Expr::Literal(l) => literal(out, l),
        Expr::Column(c) => {
            // the spelling the table declares the column with
            let declared = cols.iter().find(|d| d.name.eq_ignore_ascii_case(&c.name));
            let _ = write!(
                out,
                "`{}`",
                declared.map_or(c.name.as_str(), |d| d.name.as_str())
            );
        }
        Expr::Binary { lhs, op, rhs } => match op_text(*op) {
            Some(t) => binary(out, lhs, t, rhs, cols),
            None => {
                let _ = write!(out, "{e}");
            }
        },
        Expr::Unary {
            op: UnOp::Not,
            expr,
        } => not(out, expr, cols),
        Expr::Unary {
            op: UnOp::Neg,
            expr,
        } => {
            out.push_str("-(");
            write_expr(out, expr, cols);
            out.push(')');
        }
        Expr::IsNull { expr, negated } => {
            out.push('(');
            write_expr(out, expr, cols);
            out.push_str(if *negated {
                " is not null)"
            } else {
                " is null)"
            });
        }
        Expr::InList {
            expr,
            list: items,
            negated,
        } => {
            out.push('(');
            write_expr(out, expr, cols);
            out.push_str(if *negated { " not in (" } else { " in (" });
            list(out, items, cols);
            out.push_str("))");
        }
        Expr::Like {
            expr,
            pattern,
            negated,
            ..
        } => {
            let like = Expr::Like {
                expr: expr.clone(),
                pattern: pattern.clone(),
                negated: false,
                case_insensitive: false,
            };
            if *negated {
                out.push_str("(not(");
                write_like(out, &like, cols);
                out.push_str("))");
            } else {
                write_like(out, &like, cols);
            }
        }
        // REGEXP is case-insensitive under MySQL's default collation, which is why
        // SPG keeps it as the `'i'` form; MySQL writes it without the flag
        Expr::FunctionCall { name, args, .. }
            if name == "regexp_like"
                && args.len() == 3
                && matches!(&args[2], Expr::Literal(Literal::String(f)) if f == "i") =>
        {
            regexp(out, &args[0], &args[1], cols);
        }
        Expr::FunctionCall { name, args, .. } => {
            let _ = write!(out, "{}(", name.to_ascii_lowercase());
            list(out, args, cols);
            out.push(')');
        }
        Expr::BoolTest {
            expr,
            value,
            negated,
        } => {
            out.push('(');
            write_expr(out, expr, cols);
            out.push_str(if *negated { " is not " } else { " is " });
            out.push_str(match value {
                Some(true) => "true)",
                Some(false) => "false)",
                None => "unknown)",
            });
        }
        Expr::Cast {
            expr,
            target: spg_sql::ast::CastTarget::Text,
        } => {
            out.push_str("cast(");
            write_expr(out, expr, cols);
            out.push_str(" as char charset utf8mb4)");
        }
        Expr::Collate {
            expr, collation, ..
        } => {
            out.push('(');
            write_expr(out, expr, cols);
            let _ = write!(out, " collate {collation})");
        }
        Expr::Case {
            operand,
            branches,
            else_branch,
        } => {
            out.push_str("(case");
            if let Some(o) = operand {
                out.push(' ');
                write_expr(out, o, cols);
            }
            for (w, t) in branches {
                out.push_str(" when ");
                write_expr(out, w, cols);
                out.push_str(" then ");
                write_expr(out, t, cols);
            }
            if let Some(x) = else_branch {
                out.push_str(" else ");
                write_expr(out, x, cols);
            }
            out.push_str(" end)");
        }
        other => {
            let _ = write!(out, "{other}");
        }
    }
}

fn write_like(out: &mut String, like: &Expr, cols: &[ColumnSchema]) {
    if let Expr::Like { expr, pattern, .. } = like {
        binary(out, expr, "like", pattern, cols);
    }
}

/// The CHECK clauses of a table, by name, as MySQL lists them.
pub(crate) fn check_clauses(
    t: &spg_storage::Table,
    shown: &str,
) -> Result<Vec<(String, String)>, crate::EngineError> {
    let names = crate::system_catalog::pg_check_connames(t, shown, &t.schema().checks);
    let mut out = Vec::with_capacity(names.len());
    for (n, c) in names.into_iter().zip(&t.schema().checks) {
        let e = spg_sql::parser::parse_expression(&c.expr).map_err(crate::EngineError::Parse)?;
        out.push((n, render(&e, &t.schema().columns)));
    }
    out.sort();
    Ok(out)
}

/// MySQL's `information_schema.check_constraints`: one row per CHECK of
/// every table, with its clause as MySQL writes it.
pub(crate) fn check_constraints_view(
    cat: &spg_storage::Catalog,
    db: &str,
) -> Result<
    (
        Vec<spg_storage::ColumnSchema>,
        Vec<spg_storage::Row<'static>>,
    ),
    crate::EngineError,
> {
    use spg_storage::{ColumnSchema, DataType, Row, Value};
    let schema = [
        "constraint_catalog",
        "constraint_schema",
        "constraint_name",
        "check_clause",
    ]
    .into_iter()
    .map(|n| ColumnSchema::new(n, DataType::Text, false))
    .collect();
    let mut rows = Vec::new();
    for key in cat.visible_relation_keys() {
        let (Some(t), Some(shown)) = (cat.get_by_key(&key), cat.listed_name(&key)) else {
            continue;
        };
        for (name, clause) in check_clauses(t, shown)? {
            // this view escapes the clause's quotes and backslashes, as MySQL 9.7 lists it
            let escaped = clause.replace('\\', "\\\\").replace('\'', "\\'");
            rows.push(Row::new(alloc::vec![
                Value::text("def"),
                Value::text(String::from(db)),
                Value::text(name),
                Value::text(escaped),
            ]));
        }
    }
    Ok((schema, rows))
}
