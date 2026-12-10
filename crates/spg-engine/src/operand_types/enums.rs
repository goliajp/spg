//! Arithmetic, bitwise and prefix operators an enum operand has none of,
//! refused before any row is read and naming the enum, as PostgreSQL 18.6
//! does: `'ok'::mood + 1` is `operator does not exist: mood + integer`.
//! SPG carried the label as text, named it `text`, and answered over an
//! empty table or a NULL operand.

use alloc::boxed::Box;
use alloc::string::String;

use spg_sql::ast::{BinOp, Expr, Literal, UnOp};
use spg_storage::{Catalog, ColumnSchema};

use crate::EngineError;
use crate::eval::EvalError;

/// The enum `e` is declared as, as messages name it; `mood[]` for an
/// array constructor of it.
fn enum_of(e: &Expr, cols: &[ColumnSchema], cat: &Catalog) -> Option<String> {
    if let Expr::Array(items) = e {
        return items
            .iter()
            .find_map(|i| enum_of(i, cols, cat))
            .map(|t| alloc::format!("{t}[]"));
    }
    let key = cat.user_type_key(crate::eval::expr_enum_type_name_pub(e, cols)?)?;
    cat.enum_types().contains_key(&key).then(|| {
        let name = crate::user_casts::shown(cat, &key);
        if crate::describe::describe_expr_type(e, cols)
            .and_then(crate::describe::array_element_type)
            .is_some()
        {
            alloc::format!("{name}[]")
        } else {
            name
        }
    })
}

fn named(e: &Expr, cols: &[ColumnSchema], cat: &Catalog) -> String {
    if let Some(t) = enum_of(e, cols, cat) {
        return t;
    }
    if matches!(e, Expr::Literal(Literal::String(_) | Literal::Null)) {
        return String::from("unknown");
    }
    crate::describe::describe_expr_type(e, cols).map_or_else(
        || String::from("unknown"),
        crate::conversions::pg_type_name_for_error,
    )
}

fn missing(detail: String, binary: bool) -> EngineError {
    let hint = if binary {
        "No operator matches the given name and argument types. You might need to add explicit type casts."
    } else {
        "No operator matches the given name and argument type. You might need to add an explicit type cast."
    };
    EngineError::Eval(EvalError::TypeMismatch {
        detail: alloc::format!("operator does not exist: {detail}\nHINT:  {hint}"),
    })
}

/// Refuse the first enum operand, at any depth of `e`, of an operator no
/// enum has; one a user operator of that name may answer is left to it.
pub(crate) fn check(e: &Expr, cols: &[ColumnSchema], cat: &Catalog) -> Result<(), EngineError> {
    match e {
        Expr::Binary { lhs, op, rhs } => {
            check(lhs, cols, cat)?;
            check(rhs, cols, cat)?;
            let arithmetic = matches!(
                op,
                BinOp::Add
                    | BinOp::Sub
                    | BinOp::Mul
                    | BinOp::Div
                    | BinOp::Mod
                    | BinOp::BitAnd
                    | BinOp::BitOr
                    | BinOp::BitXor
            );
            // a domain over an enum has no comparison: `dcol < dcol`, `dcol = unknown`
            if let Some(sym) = comparison(*op)
                && (domain_enum(lhs, cols, cat).is_some() || domain_enum(rhs, cols, cat).is_some())
            {
                let name = |e| domain_enum(e, cols, cat).unwrap_or_else(|| named(e, cols, cat));
                return Err(missing(
                    alloc::format!("{} {sym} {}", name(lhs), name(rhs)),
                    true,
                ));
            }
            let sym = alloc::format!("{op}");
            if arithmetic
                && cat.operators_named(&sym).is_empty()
                && (enum_of(lhs, cols, cat).is_some() || enum_of(rhs, cols, cat).is_some())
            {
                let (l, r) = (named(lhs, cols, cat), named(rhs, cols, cat));
                return Err(missing(alloc::format!("{l} {sym} {r}"), true));
            }
            Ok(())
        }
        Expr::Unary { op, expr } => {
            check(expr, cols, cat)?;
            let sym = match op {
                UnOp::Neg => "-",
                UnOp::Plus => "+",
                UnOp::BitNot => "~",
                UnOp::Not => return Ok(()),
            };
            match enum_of(expr, cols, cat) {
                Some(t) if cat.operators_named(sym).is_empty() => {
                    Err(missing(alloc::format!("{sym} {t}"), false))
                }
                _ => Ok(()),
            }
        }
        Expr::InList {
            expr,
            list,
            negated,
        } => {
            check(expr, cols, cat)?;
            let op = if *negated { BinOp::NotEq } else { BinOp::Eq };
            list.iter().try_for_each(|i| {
                check(
                    &Expr::Binary {
                        lhs: expr.clone(),
                        op,
                        rhs: Box::new(i.clone()),
                    },
                    cols,
                    cat,
                )
            })
        }
        Expr::Cast { expr, .. } | Expr::IsNull { expr, .. } => check(expr, cols, cat),
        Expr::FunctionCall { name, args, syntax } => {
            args.iter().try_for_each(|arg| check(arg, cols, cat))?;
            // `nullif(a, b)` compares its arguments with `=`
            if let [a, b] = args.as_slice()
                && name.eq_ignore_ascii_case("nullif")
                && (domain_enum(a, cols, cat).is_some() || domain_enum(b, cols, cat).is_some())
            {
                let name = |e| domain_enum(e, cols, cat).unwrap_or_else(|| named(e, cols, cat));
                return Err(missing(alloc::format!("{} = {}", name(a), name(b)), true));
            }
            if !crate::replay_mode::older_release()
                && [
                    "lower",
                    "upper",
                    "length",
                    "char_length",
                    "character_length",
                    "octet_length",
                ]
                .iter()
                .any(|f| f.eq_ignore_ascii_case(name))
                && let [arg] = args.as_slice()
                && let Some(types) = enum_of(arg, cols, cat)
                && (*syntax == spg_sql::ast::CallSyntax::Catalog
                    || crate::default_text::user_call_args::picked(cat, name, args, cols)?
                        .is_none())
            {
                return Err(EngineError::Eval(EvalError::WrongArity {
                    name: name.clone(),
                    types,
                }));
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// The comparison `op` is, as a missing operator names it; IS DISTINCT FROM is `=`.
fn comparison(op: BinOp) -> Option<&'static str> {
    Some(match op {
        BinOp::Eq | BinOp::IsDistinctFrom | BinOp::IsNotDistinctFrom => "=",
        BinOp::NotEq => "<>",
        BinOp::Lt => "<",
        BinOp::LtEq => "<=",
        BinOp::Gt => ">",
        BinOp::GtEq => ">=",
        _ => return None,
    })
}

/// The domain over an enum `e` is of, as messages name it: a column of it,
/// a cast to it, a scalar subquery answering it, or a `coalesce`,
/// `greatest`, `least` or CASE whose arms all are of it.
fn domain_enum(e: &Expr, cols: &[ColumnSchema], cat: &Catalog) -> Option<String> {
    let key = match e {
        Expr::Column(c) => {
            let col = cols.iter().find(|k| k.name == c.name)?;
            String::from(col.user_domain_type.as_deref()?)
        }
        Expr::Cast {
            target: spg_sql::ast::CastTarget::Named(n),
            ..
        } => cat.user_type_key(n)?,
        Expr::ScalarSubquery(s) if s.from.is_some() => {
            let typing = crate::describe_sample::Typing::Static;
            let answered = crate::describe::describe_select_columns(s, cat, typing, &[], 0);
            match answered.as_slice() {
                [col] => String::from(col.user_domain_type.as_deref()?),
                _ => return None,
            }
        }
        Expr::ScalarSubquery(_) | Expr::Case { .. } => crate::eval::user_type_key_of(e, cols, cat)?,
        Expr::FunctionCall { name, .. }
            if ["coalesce", "greatest", "least"]
                .iter()
                .any(|n| name.eq_ignore_ascii_case(n)) =>
        {
            crate::eval::user_type_key_of(e, cols, cat)?
        }
        _ => return None,
    };
    // a domain over an array of the enum compares as that array does
    if super::enum_label::over_array(cat, &key) {
        return None;
    }
    cat.domain_enum_base(&key)?;
    Some(crate::user_casts::shown(cat, &key))
}
