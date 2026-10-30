//! A FROM-position call (`from nextval('s') x(n)`) is a name and its
//! arguments, no expression the statement walk sees: it is marked as the
//! call it stands for.

use core::cell::RefCell;

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CallSyntax, Expr, SelectStatement};

use super::{Op, mark_expr};

/// `s`'s expressions through `on_expr`, then its FROM-position calls.
pub(super) fn mark_select(
    s: &mut SelectStatement,
    on_expr: &mut dyn FnMut(&mut Expr) -> Result<(), crate::EngineError>,
    found: &RefCell<Vec<(Op, String)>>,
    cat: &spg_storage::Catalog,
) -> Result<(), crate::EngineError> {
    crate::substitute::walk_select_exprs_mut(s, &mut |e| on_expr(e))?;
    crate::from_call_args::each_call_mut(s, &mut |call| {
        let mut e = Expr::FunctionCall {
            syntax: CallSyntax::Written,
            name: core::mem::take(&mut call.0),
            args: core::mem::take(&mut call.1),
        };
        mark_expr(&mut e, found, cat)?;
        if let Expr::FunctionCall { name, args, .. } = e {
            *call = (name, args);
        }
        Ok(())
    })
}
