use spg_sql::ast::Expr;
use spg_sql::namespace::{is_qualified, schema_of};
use spg_storage::{Catalog, ColumnSchema};

use crate::user_operators::extension_spelling::builtin_for;
use crate::{EngineError, eval::EvalError};

pub(super) fn is_catalog(name: &str) -> bool {
    is_qualified(name) && schema_of(name) == "pg_catalog"
}

pub(super) fn check(e: &Expr, cols: &[ColumnSchema], cat: &Catalog) -> Result<(), EngineError> {
    let Expr::UserOperator {
        name,
        left,
        right,
        token,
    } = e
    else {
        return Ok(());
    };
    let typed = |expr: &Expr| super::typed(expr, cols);
    let Some(Expr::Binary { lhs, op, rhs }) =
        builtin_for(cat, name, left.as_deref(), right, &typed)
    else {
        return Ok(());
    };
    super::operators::check(&lhs, op, &rhs, cols, cat)
        .and_then(|()| super::arithmetic::check(&lhs, op, &rhs, cols, cat))
        .map_err(|error| match &error {
            EngineError::Eval(EvalError::TypeMismatch { detail })
                if detail.starts_with("operator does not exist: ")
                    || detail.starts_with("operator is not unique: ") =>
            {
                EngineError::At {
                    token: *token,
                    inner: alloc::boxed::Box::new(error),
                }
            }
            _ => error,
        })
}
