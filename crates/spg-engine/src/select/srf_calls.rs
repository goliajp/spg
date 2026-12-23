//! Which calls return a set. A user function is decided by the overload
//! the call reaches, not by its name: `f(int) RETURNS int` beside
//! `f(text) RETURNS SETOF int` makes `f(x)` over an integer column one
//! value (matches PG18 behavior).

use super::*;
use crate::default_text::user_call_args;
use crate::default_text::user_resolve::Reached;

fn declared_set(f: &spg_storage::FunctionDef) -> bool {
    let r = f.returns.trim().to_ascii_uppercase();
    r.starts_with("SETOF") || r.starts_with("TABLE(")
}

impl Engine {
    /// Whether `e` is a set-returning call, its arguments read over
    /// `cols`: `None` where the overloads of a user function that take that
    /// many arguments disagree and an argument's type is not known here.
    pub(crate) fn srf_node_in(&self, e: &Expr, cols: &[ColumnSchema]) -> Option<bool> {
        if is_top_level_unnest(e) {
            return Some(true);
        }
        let Expr::FunctionCall { name, args, syntax } = e else {
            return Some(false);
        };
        if crate::table_fn_shape::returns_set(&name.to_ascii_lowercase()) {
            return Some(true);
        }
        // a built-in, whatever functions the path holds
        if *syntax == spg_sql::ast::CallSyntax::Sql {
            return Some(false);
        }
        let cat = self.active_catalog();
        let all = cat.functions_on_path(name);
        let taking: Vec<&spg_storage::FunctionDef> = (all.iter().copied())
            .filter(|f| crate::routine_defaults::takes(f, args.len()))
            .collect();
        let pool = if taking.is_empty() { all } else { taking };
        match pool.iter().filter(|f| declared_set(f)).count() {
            0 => Some(false),
            n if n == pool.len() => Some(true),
            _ => match user_call_args::reach(cat, name, args, cols) {
                Some((_, Ok(Reached::User(def, _)))) => Some(declared_set(def)),
                // no single overload fits by type (`f(1.5)`): the call is
                // refused as one that does not exist, PG's first question
                Some((_, Err(_))) => Some(false),
                _ => None,
            },
        }
    }

    /// Is THIS node a set-returning call: a built-in one, or a user
    /// function's where the overload it may reach returns a set. A target
    /// list expands an undecided call, which runs as the overload its
    /// values choose.
    pub(crate) fn is_srf_node(&self, e: &Expr) -> bool {
        self.srf_node_in(e, &[]).unwrap_or(true)
    }

    /// Does an SRF appear ANYWHERE in this expression (not only as its root)?
    pub(crate) fn expr_contains_srf(&self, e: &Expr) -> bool {
        let mut found = false;
        let mut probe = e.clone();
        crate::expr_analysis::rewrite_nodes_mut(&mut probe, &mut |n| {
            if self.is_srf_node(n) {
                found = true;
                return true;
            }
            false
        });
        found
    }

    /// Whether the node `n` is a call that returns a set by PG's catalog,
    /// a clause that may not have one refuses: its arguments read over
    /// `cols`; a built-in that returns one record (`pg_get_sequence_data`)
    /// or a call whose overload is not decided is not.
    pub(crate) fn refused_set_call(&self, n: &Expr, cols: &[ColumnSchema]) -> bool {
        matches!(n, Expr::FunctionCall { name, .. }
            if !crate::table_fn_shape::one_record(name))
            && self.srf_node_in(n, cols) == Some(true)
    }

    /// The name of the first such call in `e`, a subquery's own target list
    /// aside.
    pub(crate) fn set_call_in(&self, e: &Expr, cols: &[ColumnSchema]) -> Option<String> {
        let mut call = None;
        crate::expr_analysis::rewrite_nodes_mut(&mut e.clone(), &mut |n| {
            if call.is_none()
                && self.refused_set_call(n, cols)
                && let Expr::FunctionCall { name, .. } = &*n
            {
                call = Some(spg_sql::namespace::bare_of(name).to_string());
            }
            call.is_some()
        });
        call
    }

    /// The rows one call yields for an input row: one value for a user
    /// call the types of its arguments here resolve to a scalar overload.
    pub(super) fn srf_values(
        &self,
        expr: &Expr,
        row: &Row<'static>,
        ctx: &EvalContext<'_>,
    ) -> Result<Vec<Value<'static>>, EngineError> {
        if self.srf_node_in(expr, ctx.columns) == Some(false) {
            let v = eval::eval_expr(expr, row, ctx).map_err(EngineError::Eval)?;
            return Ok(alloc::vec![v]);
        }
        self.set_values(expr, row, ctx)
    }

    /// Whether `e` has a call that may return a set, its arguments' types
    /// not yet known: only then are the columns in scope described.
    pub(crate) fn may_call_set(&self, e: &Expr) -> bool {
        let mut found = false;
        crate::describe::walk_expr(e, &mut |n| {
            found = found || self.srf_node_in(n, &[]) != Some(false);
        });
        found
    }
}

/// A built-in that returns one record, where one value is wanted (a
/// predicate, an argument): the record its one row makes.
pub(crate) fn one_record_value(
    name: &str,
    args: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Option<Value<'static>>, EvalError> {
    let (true, Some(engine)) = (crate::table_fn_shape::one_record(name), ctx.engine) else {
        return Ok(None);
    };
    let call = Expr::FunctionCall {
        syntax: spg_sql::ast::CallSyntax::Written,
        name: name.to_string(),
        args: args.to_vec(),
    };
    let values =
        (engine.set_values(&call, row, ctx)).map_err(crate::plpgsql::errors::engine_to_eval)?;
    Ok(Some(values.into_iter().next().unwrap_or(Value::Null)))
}
