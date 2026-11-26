//! A minus in a default, as PostgreSQL's deparse prints the expression its
//! analysis leaves.

use alloc::string::String;

use spg_sql::ast::{Expr, Literal};
use spg_storage::DataType;

/// `- inner`: a number literal folded into a negative constant, anything
/// else a minus over its operand as a default prints it.
pub(super) fn negated(inner: &Expr) -> String {
    negative_constant(inner).unwrap_or_else(|| {
        // a time is negated as the interval it implicitly casts to
        match crate::describe::describe_expr_type(inner, &[]) {
            Some(DataType::Time) => alloc::format!("(- ({})::interval)", super::nested(inner)),
            _ => alloc::format!("(- {})", super::nested(inner)),
        }
    })
}

/// A minus over a number literal as PostgreSQL prints it: the parser folds
/// it into a negative constant of the literal's type, `'-1'::integer`,
/// `'-9999999999'::bigint`, `'-1.5'::numeric`.
pub(crate) fn negative_constant(inner: &Expr) -> Option<String> {
    Some(match inner {
        Expr::Literal(Literal::Integer(n)) if i32::try_from(-*n).is_ok() => {
            alloc::format!("'-{n}'::integer")
        }
        Expr::Literal(Literal::Integer(n)) => alloc::format!("'-{n}'::bigint"),
        Expr::Literal(Literal::Float(_) | Literal::NumericBig(_) | Literal::Numeric { .. }) => {
            alloc::format!("'-{inner}'::numeric")
        }
        // a minus over a minus over a number cancels: the parser folds both
        Expr::Unary {
            op: spg_sql::ast::UnOp::Neg,
            expr,
        } => positive_constant(expr)?,
        _ => return None,
    })
}

/// A number literal under an even count of minuses, as its constant prints.
fn positive_constant(e: &Expr) -> Option<String> {
    match e {
        Expr::Literal(Literal::Integer(_) | Literal::Float(_) | Literal::NumericBig(_))
        | Expr::Literal(Literal::Numeric { .. }) => Some(super::nested(e)),
        Expr::Unary {
            op: spg_sql::ast::UnOp::Neg,
            expr,
        } => negative_constant(expr),
        _ => None,
    }
}
