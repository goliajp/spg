//! A minus sign on a parameter no type is declared for has no operator to
//! choose: PostgreSQL 18.6 refuses it when the statement is prepared, before
//! any value is fitted to its column. A declared parameter takes its type's
//! minus, and the values bound later are not looked at again.

use alloc::string::String;
use core::cell::Cell;

use spg_sql::ast::{Expr, Statement, UnOp};

use crate::EngineError;
use crate::eval::EvalError;
use crate::substitute::{
    walk_delete_exprs_mut, walk_insert_exprs_mut, walk_merge_exprs_mut, walk_select_exprs_mut,
    walk_update_exprs_mut,
};

/// Refuse `stmt` when it negates a parameter `types` declares no type for.
pub(super) fn refuse(stmt: &Statement, types: &[String]) -> Result<(), EngineError> {
    if crate::replay_mode::active() {
        return Ok(());
    }
    let found = Cell::new(false);
    let on = |n: &mut Expr| {
        if let Expr::Unary {
            op: UnOp::Neg,
            expr,
        } = n
            && let Expr::Placeholder(k) = **expr
            && types
                .get(usize::from(k).wrapping_sub(1))
                .is_none_or(|t| matches!(t.as_str(), "" | "unknown"))
        {
            found.set(true);
        }
    };
    let mut each = |e: &mut Expr| super::every_node(e, &on);
    let mut stmt = stmt.clone();
    // EXPLAIN prepares the statement it explains
    while let Statement::Explain(x) = stmt {
        stmt = *x.inner;
    }
    let _ = match &mut stmt {
        Statement::Select(s) => walk_select_exprs_mut(s, &mut each),
        Statement::Insert(i) => walk_insert_exprs_mut(i, &mut each),
        Statement::Update(u) => walk_update_exprs_mut(u, &mut each),
        Statement::Delete(d) => walk_delete_exprs_mut(d, &mut each),
        Statement::Merge(m) => walk_merge_exprs_mut(m, &mut each),
        _ => Ok(()),
    };
    if !found.get() {
        return Ok(());
    }
    Err(EngineError::Eval(EvalError::TypeMismatch {
        detail: String::from(
            "operator is not unique: - unknown\nHINT:  Could not choose a best candidate \
             operator. You might need to add explicit type casts.",
        ),
    }))
}
