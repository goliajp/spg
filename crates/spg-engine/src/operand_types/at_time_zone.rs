//! `x AT TIME ZONE z` is `pg_catalog.timezone(z, x)`, and PostgreSQL 18.6
//! refuses it at analysis when no form takes the declared types: a text or
//! an integer `x` (a date reads as timestamptz), an integer zone. SPG read a
//! text `x` as a timestamp at run time, and asked nothing over no rows.

use spg_sql::ast::{CallSyntax, Expr, Literal};
use spg_storage::{ColumnSchema, DataType};

use crate::EngineError;
use crate::eval::EvalError;

pub(super) fn check(e: &Expr, cols: &[ColumnSchema]) -> Result<(), EngineError> {
    let Expr::FunctionCall {
        name,
        args,
        syntax: CallSyntax::Sql,
    } = e
    else {
        return Ok(());
    };
    let [zone, x] = args.as_slice() else {
        return Ok(());
    };
    if !name.eq_ignore_ascii_case("timezone") {
        return Ok(());
    }
    let named = |e: &Expr| match e {
        Expr::Literal(Literal::String(_)) => Some("unknown"),
        e => super::typed(e, cols).and_then(crate::eval::pg_typeof_name_for_datatype),
    };
    let value_ok = super::typed(x, cols).is_none_or(|t| {
        matches!(
            t,
            DataType::Timestamp
                | DataType::Timestamptz
                | DataType::Time
                | DataType::TimeTz
                | DataType::Date
        )
    });
    let zone_ok = super::typed(zone, cols).is_none_or(|t| {
        matches!(
            t,
            DataType::Text
                | DataType::Varchar(_)
                | DataType::Char(_)
                | DataType::Name
                | DataType::Interval
        )
    });
    match (value_ok && zone_ok, named(zone), named(x)) {
        (false, Some(z), Some(v)) => Err(EngineError::Eval(EvalError::TypeMismatch {
            detail: alloc::format!(
                "function pg_catalog.timezone({z}, {v}) does not exist\nHINT:  No function matches \
                 the given name and argument types. You might need to add explicit type casts."
            ),
        })),
        _ => Ok(()),
    }
}
