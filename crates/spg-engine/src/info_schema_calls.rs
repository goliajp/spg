//! A bare call of an `information_schema` helper (`_pg_expandarray(…)`),
//! bound to the schema when the search path lists it; on any other path no
//! function has that name.

use alloc::string::String;

use spg_sql::ast::{Expr, SelectStatement, Statement};
use spg_storage::Catalog;

use crate::eval::functions::info_schema_helpers::{is_helper, reached, refused};
use crate::substitute::{
    walk_delete_exprs_mut, walk_insert_exprs_mut, walk_select_exprs_mut, walk_update_exprs_mut,
};
use crate::{Engine, EngineError};

const SCHEMA: &str = "information_schema";

/// Bind each such call of `stmt`. Whether any was there: the path decided
/// it, which a cached plan may not outlive.
pub(crate) fn bind_statement(cat: &Catalog, stmt: &mut Statement) -> bool {
    if !cat.schema_on_path(SCHEMA) {
        return false;
    }
    let mut bound = false;
    let mut each = |e: &mut Expr| {
        bind_expr(cat, e, &mut bound);
        Ok(())
    };
    let _ = match stmt {
        Statement::Insert(i) => walk_insert_exprs_mut(i, &mut each),
        Statement::Update(u) => walk_update_exprs_mut(u, &mut each),
        Statement::Delete(d) => walk_delete_exprs_mut(d, &mut each),
        Statement::Select(s) => walk_select_exprs_mut(s, &mut each),
        _ => Ok(()),
    };
    match stmt {
        Statement::Select(s) => bind_from(cat, s, &mut bound),
        Statement::Insert(i) => {
            if let Some(s) = &mut i.select_source {
                bind_from(cat, s, &mut bound);
            }
        }
        _ => {}
    }
    bound
}

/// `s` with such calls bound, when it has any left: a query no statement
/// pass went over: a function's body, what an UPDATE or a DELETE reads.
pub(crate) fn bound(cat: &Catalog, s: &SelectStatement) -> Option<SelectStatement> {
    if !cat.schema_on_path(SCHEMA) {
        return None;
    }
    let mut named = false;
    crate::statement_calls::each(s, &mut |name, _| named |= is_helper(name));
    let (mut s, mut bound) = (named.then(|| s.clone())?, false);
    bind_in(cat, &mut s, &mut bound);
    bound.then_some(s)
}

/// [`bind_statement`] for a view's body, which keeps what it was made with.
pub(crate) fn bind_select(cat: &Catalog, s: &mut SelectStatement) {
    if cat.schema_on_path(SCHEMA) {
        bind_in(cat, s, &mut false);
    }
}

impl Engine {
    /// The schemas the search path looks in before the built-in `name`'s,
    /// which for a helper is where the path lists `information_schema`.
    pub(crate) fn ahead_of_builtin(&self, name: &str) -> alloc::vec::Vec<String> {
        if !is_helper(name) {
            let raw = self.session_param("search_path");
            return crate::eval::functions::user_first::ahead_of_catalog(raw);
        }
        let path = self.active_catalog().effective_search_path();
        path.into_iter().take_while(|s| s != SCHEMA).collect()
    }
}

fn bind_in(cat: &Catalog, s: &mut SelectStatement, bound: &mut bool) {
    bind_from(cat, s, bound);
    let _ = walk_select_exprs_mut(s, &mut |e| {
        bind_expr(cat, e, bound);
        Ok(())
    });
}

/// The calls FROM makes, at any depth.
fn bind_from(cat: &Catalog, s: &mut SelectStatement, bound: &mut bool) {
    let _ = crate::from_call_args::each_call_mut(s, &mut |call| {
        bind_name(cat, &mut call.0, &call.1, bound);
        Ok(())
    });
}

fn bind_expr(cat: &Catalog, e: &mut Expr, bound: &mut bool) {
    let bound = core::cell::RefCell::new(bound);
    let _ = e.for_each_node_mut::<EngineError>(
        &mut |n| {
            // one it would refuse stays bare, as the refusal names it
            if let Expr::FunctionCall { name, args, .. } = n
                && !refused_constants(name, args)
            {
                bind_name(cat, name, args, &mut bound.borrow_mut());
            }
            Ok(())
        },
        &mut |sub| {
            bind_in(cat, sub, &mut bound.borrow_mut());
            Ok(())
        },
    );
}

/// Whether the types of `args`, none of them a column's, are refused.
fn refused_constants(name: &str, args: &[Expr]) -> bool {
    is_helper(name)
        && crate::row_args::call_types(args, &[], &[])
            .is_some_and(|types| refused(name, name, args, &types).is_some())
}

fn bind_name(cat: &Catalog, name: &mut String, args: &[Expr], bound: &mut bool) {
    if is_helper(name) && reached(Some(cat), name, args, &[]).is_some() {
        *name = alloc::format!("{SCHEMA}{}{name}", spg_sql::namespace::SEP);
        *bound = true;
    }
}
