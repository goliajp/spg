//! `~`, `~*` and their negations take text on both sides, or a type
//! PostgreSQL 18.6 casts to text implicitly; any other declared type is
//! refused before a row is read, naming the operator. SPG raised its own
//! message per row instead, and so accepted the expression over no rows and
//! in a view.

use spg_sql::ast::{CallSyntax, Expr};
use spg_storage::{Catalog, ColumnSchema, DataType, TextKind};

use crate::EngineError;
use crate::eval::EvalError;

fn reads_as_text(t: &DataType) -> bool {
    matches!(
        t,
        DataType::Text
            | DataType::Varchar(_)
            | DataType::Char(_)
            | DataType::Name
            | DataType::Char1
            | DataType::PgNodeTree
            | DataType::TextTyped(
                TextKind::PgNdistinct | TextKind::PgDependencies | TextKind::PgMcvList
            )
    )
}

/// A regex match operator over `e`, under the PostgreSQL dialect (`pg`).
pub(super) fn check(
    e: &Expr,
    cols: &[ColumnSchema],
    pg: Option<&Catalog>,
) -> Result<(), EngineError> {
    let Expr::FunctionCall {
        syntax: syntax @ (CallSyntax::Operator | CallSyntax::NegatedOperator),
        name,
        args,
    } = e
    else {
        return Ok(());
    };
    if pg.is_none() || name != "regexp_like" || args.len() < 2 {
        return Ok(());
    }
    let (l, r) = (super::typed(&args[0], cols), super::typed(&args[1], cols));
    if l.iter().chain(&r).all(reads_as_text) {
        return Ok(());
    }
    let name = |t: Option<DataType>| {
        t.and_then(crate::eval::pg_typeof_name_for_datatype)
            .unwrap_or("unknown")
    };
    let not = if *syntax == CallSyntax::NegatedOperator {
        "!"
    } else {
        ""
    };
    let op = if args.len() > 2 { "~*" } else { "~" };
    Err(EngineError::Eval(EvalError::TypeMismatch {
        detail: alloc::format!(
            "operator does not exist: {} {not}{op} {}\nHINT:  No operator matches the given name \
             and argument types. You might need to add explicit type casts.",
            name(l),
            name(r)
        ),
    }))
}
