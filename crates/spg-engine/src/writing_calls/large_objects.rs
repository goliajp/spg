//! The large-object functions among the calls a statement makes row by
//! row. They change the catalog, which a value is computed without, so like
//! a body that writes they run before the statement reads their values:
//! once for each row, as on PostgreSQL 18.6, with its columns as arguments.

use alloc::string::String;

use spg_sql::ast::{Expr, SelectStatement};

use crate::{Engine, EngineError};

/// `name` as the large-object function it calls, `pg_catalog`'s, if any;
/// whether it was written with `pg_catalog.`.
fn large_object_function(name: &str) -> Option<(String, bool)> {
    let lc = name.to_ascii_lowercase();
    let (bare, written) = match lc.strip_prefix("pg_catalog.") {
        Some(bare) => (bare, true),
        None if lc.contains('.') || spg_sql::namespace::is_qualified(&lc) => return None,
        None => (lc.as_str(), false),
    };
    (crate::system_catalog::lo_procs::FUNCS.iter())
        .any(|f| f.1 == bare)
        .then(|| (String::from(bare), written))
}

/// A large-object function's value as an expression: `lo_get` yields
/// bytea, and the AST has no bytes literal, so the hex text it folds to is
/// cast back, or `length()` answered 12 for five bytes.
pub(crate) fn large_object_value_expr(v: spg_storage::Value<'static>) -> Expr {
    let bytes = matches!(v, spg_storage::Value::Bytes(_));
    let literal = Expr::Literal(crate::value_to_literal(v));
    if !bytes {
        return literal;
    }
    Expr::Cast {
        expr: alloc::boxed::Box::new(literal),
        target: spg_sql::ast::CastTarget::Bytea,
    }
}

impl Engine {
    /// Whether `n` calls a large-object function: `pg_catalog`'s written, or
    /// a bare name no user function answers to.
    pub(super) fn is_large_object_call(&self, n: &Expr) -> bool {
        let Expr::FunctionCall { name, .. } = n else {
            return false;
        };
        large_object_function(name).is_some_and(|(_, written)| {
            written || self.active_catalog().functions_on_path(name).is_empty()
        })
    }

    /// Whether an expression of `exprs` calls one.
    pub(super) fn calls_large_objects<'e>(
        &self,
        exprs: impl IntoIterator<Item = &'e Expr>,
    ) -> bool {
        let mut found = false;
        for e in exprs {
            crate::describe::walk_expr(e, &mut |n| found |= self.is_large_object_call(n));
        }
        found
    }

    /// Whether `s` calls one anywhere.
    pub(super) fn select_calls_large_objects(&self, s: &SelectStatement) -> bool {
        let mut found = false;
        crate::describe::walk_select(s, &mut |n| found |= self.is_large_object_call(n));
        found
    }

    /// The large-object call `n`, its arguments values by now, as its value.
    pub(super) fn large_object_call_value(
        &mut self,
        n: &Expr,
    ) -> Result<Option<Expr>, EngineError> {
        let Expr::FunctionCall { name, args, .. } = n else {
            return Ok(None);
        };
        let Some((lc, _)) = large_object_function(name) else {
            return Ok(None);
        };
        let v = self.eval_large_object_call(&lc, args)?;
        Ok(v.map(large_object_value_expr))
    }
}
