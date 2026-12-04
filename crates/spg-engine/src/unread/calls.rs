//! The built-in calls an unread output may be dropped with: PostgreSQL 18.6
//! drops any but a volatile or set-returning one, once analysis has found
//! the function for the types it is called with.

use alloc::vec::Vec;

use spg_sql::ast::{Expr, Literal};
use spg_storage::{Catalog, ColumnSchema};

use crate::default_text::{Arg, resolve};

/// Whether the call `e` is of an immutable built-in that takes its
/// arguments, each of a type known from `cols`.
pub(super) fn immutable(cat: &Catalog, e: &Expr, cols: &[ColumnSchema]) -> bool {
    let Expr::FunctionCall { name, args, .. } = e else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    if !crate::default_text::builtin_procs::is_name(&lower)
        || crate::mutable_builtins::is_mutable_builtin(&lower)
        || !cat.functions_on_path(name).is_empty()
    {
        return false;
    }
    let types: Option<Vec<Arg>> = (args.iter())
        .map(|a| {
            if matches!(a, Expr::Literal(Literal::String(_)))
                || crate::operand_types::made_here(a, cols)
            {
                return None;
            }
            let shape = crate::describe::describe_expr_in(a, cols, Some(cat))?;
            Some(Arg::Known(crate::system_catalog::pg_type_oid(shape.ty)))
        })
        .collect();
    types.is_some_and(|t| resolve(&lower, &t).is_some())
}
