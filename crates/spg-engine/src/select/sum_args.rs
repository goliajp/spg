//! The argument types the built-in `sum` and `avg` take, judged before a
//! statement runs, after every other check (`sum(abs(t))` is abs's), as
//! PostgreSQL 18.6 resolves the call: a type neither takes is `function sum(text) does not exist`,
//! and an argument of no type yet (a bare literal, NULL) fits more than
//! one of them. A user aggregate of the name leaves the call to its own
//! resolution.

use alloc::borrow::Cow;

use spg_sql::ast::{Expr, SelectItem, SelectStatement};
use spg_storage::{Catalog, ColumnSchema};

use crate::eval::{EvalError, NO_FUNCTION_HINT};
use crate::{Engine, EngineError};

const SUM: &[&str] = &[
    "smallint",
    "integer",
    "bigint",
    "numeric",
    "real",
    "double precision",
    "interval",
    "money",
    "vector",
    "halfvec",
];

fn raised(sqlstate: &'static str, message: alloc::string::String) -> EngineError {
    EngineError::Eval(EvalError::Raised {
        sqlstate: Cow::Borrowed(sqlstate),
        message,
    })
}

impl Engine {
    /// The first of `stmt`'s calls of the built-in `sum` or `avg` over a
    /// type it does not take.
    pub(crate) fn validate_builtin_sums(&self, stmt: &SelectStatement) -> Result<(), EngineError> {
        let mut calls = alloc::vec::Vec::new();
        for it in &stmt.items {
            if let SelectItem::Expr { expr, .. } = it {
                super::call_names::collect_function_calls(expr, &mut calls);
            }
        }
        let order_by = stmt.order_by.iter().map(|o| &o.expr);
        for e in stmt.where_.iter().chain(&stmt.having).chain(order_by) {
            super::call_names::collect_function_calls(e, &mut calls);
        }
        let cat = self.active_catalog();
        let cols = super::from_columns(cat, stmt);
        let refused = calls.iter().find_map(|(n, a)| refused(cat, n, a, &cols));
        refused.map_or(Ok(()), Err)
    }
}

/// The error PostgreSQL gives `name(args)` where it is the built-in `sum`
/// or `avg` over a type it does not take.
fn refused(cat: &Catalog, name: &str, args: &[Expr], cols: &[ColumnSchema]) -> Option<EngineError> {
    if !matches!(name, "sum" | "avg") || !cat.aggregates_on_path(name).is_empty() {
        return None;
    }
    let [arg] = args else { return None };
    let ty = crate::select::static_arg_type(arg, cols).or_else(|| {
        let ty = crate::describe::describe_expr_type(arg, cols)?;
        Some(crate::conversions::pg_type_name_for_error(ty))
    })?;
    if ty == "unknown" {
        return Some(raised(
            "42725",
            alloc::format!(
                "function {name}(unknown) is not unique\nHINT:  Could not choose a best candidate function. You might need to add explicit type casts."
            ),
        ));
    }
    // avg over money is SPG's on purpose, a superset with no correctness risk
    (!SUM.contains(&ty.as_str())).then(|| {
        raised(
            "42883",
            alloc::format!("function {name}({ty}) does not exist{NO_FUNCTION_HINT}"),
        )
    })
}
