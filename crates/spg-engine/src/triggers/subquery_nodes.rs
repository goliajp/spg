//! A subquery inside a PL/pgSQL expression runs when the expression is
//! evaluated, so it sees what the body wrote before it.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem, SelectStatement, Statement};
use spg_storage::{ColumnSchema, Row, Value};

use super::{
    SelectIntoResolver, substitute_locals, substitute_new_old,
    substitute_trigger_context_in_select, value_to_literal_expr,
};
use crate::eval::EvalError;

/// Replace `node`, when it is a subquery or a test against one (`EXISTS`,
/// `IN`, a row comparison), with the value it has now.
pub(super) fn resolve(
    node: &mut Expr,
    (new_row, old_row): (Option<&Row<'static>>, Option<&Row<'static>>),
    locals: &BTreeMap<String, Value>,
    columns: &[ColumnSchema],
    resolver: &SelectIntoResolver<'_>,
) -> Result<(), EvalError> {
    if !matches!(
        node,
        Expr::ScalarSubquery(_)
            | Expr::Exists { .. }
            | Expr::InSubquery { .. }
            | Expr::RowInSubquery { .. }
            | Expr::RowCmpSubquery { .. }
    ) {
        return Ok(());
    }
    substitute(node, (new_row, old_row), locals, columns)?;
    let select = match &*node {
        Expr::ScalarSubquery(s) => (**s).clone(),
        test => SelectStatement {
            items: alloc::vec![SelectItem::Expr {
                expr: test.clone(),
                alias: None,
            }],
            ..SelectStatement::default()
        },
    };
    let v =
        resolver(&Statement::Select(select)).map_err(crate::plpgsql::errors::into_eval_error)?;
    *node = value_to_literal_expr(&[], 0, v);
    Ok(())
}

/// NEW, OLD and the variables inside a subquery or a test against one, and
/// beside it (`new.a IN (SELECT …)`): the row is a constant to the subquery
/// as to the rest of the statement (`EXISTS (… WHERE k = old.a)`).
pub(super) fn substitute(
    node: &mut Expr,
    (new_row, old_row): (Option<&Row<'static>>, Option<&Row<'static>>),
    locals: &BTreeMap<String, Value>,
    columns: &[ColumnSchema],
) -> Result<(), EvalError> {
    let (sub, outer): (&mut SelectStatement, Vec<&mut Expr>) = match node {
        Expr::ScalarSubquery(s) | Expr::Exists { subquery: s, .. } => (s, Vec::new()),
        Expr::InSubquery { expr, subquery, .. } => (subquery, alloc::vec![&mut **expr]),
        Expr::RowInSubquery { row, subquery, .. } | Expr::RowCmpSubquery { row, subquery, .. } => {
            (subquery, row.iter_mut().collect())
        }
        _ => return Ok(()),
    };
    substitute_trigger_context_in_select(sub, new_row, old_row, locals, columns)?;
    for e in outer {
        substitute_locals(e, locals);
        substitute_new_old(e, new_row, old_row, columns)?;
    }
    Ok(())
}

/// Whether `e` casts to a type only the catalog knows (a composite, enum
/// or domain) or to a name it looks up (`'f'::regproc`), reads a session
/// parameter or calls a user function by a built-in's name, none of which
/// the row evaluator can.
pub(super) fn needs_catalog(e: &Expr, locals: &BTreeMap<String, Value>) -> bool {
    use spg_sql::ast::CastTarget;
    let mut found = false;
    crate::describe::walk_expr(e, &mut |n| {
        found |= match n {
            Expr::Cast {
                target: CastTarget::Named(name),
                ..
            } => {
                !crate::eval::cast::builtin_target_resolves(name, false)
                    || name.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("reg"))
            }
            Expr::Cast {
                target: CastTarget::RegType | CastTarget::RegClass,
                ..
            } => true,
            Expr::FunctionCall { name, .. } => crate::event_triggers::asks(name),
            _ => false,
        };
    });
    found
        || crate::eval::dml_session::reads_setting(e)
        || crate::plpgsql::user_calls::made_by(e, locals)
}

/// `e`, whose variables are already values, evaluated by the engine.
pub(super) fn by_engine(
    e: Expr,
    resolver: &SelectIntoResolver<'_>,
) -> Result<Value<'static>, EvalError> {
    let select = SelectStatement {
        items: alloc::vec![SelectItem::Expr {
            expr: e,
            alias: None
        }],
        ..SelectStatement::default()
    };
    resolver(&Statement::Select(select)).map_err(crate::plpgsql::errors::into_eval_error)
}

/// Whether `out` failed on a function the row evaluator, which has no
/// catalog, does not know: it may be the user's, which the engine calls.
pub(super) fn unknown_function(out: &Result<Value<'static>, EvalError>) -> bool {
    match out {
        Err(EvalError::WrongArity { .. }) => true,
        Err(EvalError::TypeMismatch { detail }) => {
            detail.starts_with("function ") && detail.contains(") does not exist")
        }
        _ => false,
    }
}
