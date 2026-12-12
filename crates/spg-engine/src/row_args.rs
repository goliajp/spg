//! A call given a FROM item's whole row (`f(t)`), judged before the scan
//! against the functions of its name, as PostgreSQL 18.6 judges it.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectStatement};
use spg_sql::namespace::bare_of;
use spg_storage::{ColumnSchema, FunctionDef};

use crate::conversions::pg_type_name_for_error;
use crate::eval::functions::info_schema_helpers::is_helper;
use crate::eval::{EvalError, NO_FUNCTION_HINT};
use crate::select::static_arg_type;
use crate::{Engine, EngineError};

/// The row type `a` has when it is a bare name standing for one of `rows`.
pub(crate) fn row_of(a: &Expr, rows: &[(String, String)]) -> Option<String> {
    let Expr::Column(c) = a else {
        return None;
    };
    let named = |(n, _): &&(String, String)| n.eq_ignore_ascii_case(&c.name);
    c.qualifier
        .is_none()
        .then(|| rows.iter().find(named).map(|(_, t)| t.clone()))?
}

/// The arguments' types as PostgreSQL's message names them, when every one
/// is known.
pub(crate) fn call_types(
    args: &[Expr],
    cols: &[ColumnSchema],
    rows: &[(String, String)],
) -> Option<Vec<String>> {
    args.iter()
        .map(|a| {
            // a parameter has no type until the function chosen gives it one
            matches!(a, Expr::Placeholder(_))
                .then(|| String::from("unknown"))
                .or_else(|| static_arg_type(a, cols))
                .or_else(|| crate::row_args::row_of(a, rows))
                .or_else(|| {
                    crate::describe::describe_expr_type(a, cols).map(pg_type_name_for_error)
                })
        })
        .collect()
}

/// A named argument's value, or the argument itself.
fn unnamed(a: &Expr) -> &Expr {
    match a {
        Expr::NamedArg { expr, .. } => expr,
        other => other,
    }
}

/// The type of `f`'s parameter that argument `i`, `a`, fills: a named one
/// by its name, a positional one past the fixed ones by the element of a
/// VARIADIC array.
fn slot_type(f: &FunctionDef, i: usize, a: &Expr) -> Option<String> {
    let input = spg_storage::signature::input_args(&f.args_repr);
    let declared = spg_storage::function_arg_types(&input);
    if let Expr::NamedArg { name, .. } = a {
        let names = spg_storage::function_arg_names(&input);
        let at = names.iter().position(|p| p.eq_ignore_ascii_case(name))?;
        return declared.get(at).cloned();
    }
    let last = declared.len().checked_sub(1)?;
    if !crate::routine_defaults::variadic(f) || i < last {
        return declared.get(i).cloned();
    }
    let d = declared.get(last)?.trim();
    Some(String::from(match d.strip_suffix("[]") {
        Some(elem) => elem,
        None if d.eq_ignore_ascii_case("anyarray") => "anyelement",
        None if d.eq_ignore_ascii_case("anycompatiblearray") => "anycompatible",
        None => d,
    }))
}

impl Engine {
    /// The refusal of a call `stmt` makes in FROM, whose arguments are typed
    /// by the items beside it.
    pub(crate) fn unresolved_from_call(&self, stmt: &SelectStatement) -> Option<EngineError> {
        let from = stmt.from.as_ref()?;
        let items = core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table));
        let calls = items.filter_map(|t| t.table_fn_call.as_deref());
        let mut cols = None;
        calls
            .filter(|(name, _)| {
                is_helper(bare_of(name)) || crate::table_fn_shape::columns(name).is_none()
            })
            .find_map(|(name, args)| {
                let cols = cols.get_or_insert_with(|| {
                    crate::describe::columns::named(self.active_catalog(), stmt)
                });
                let refused = self.unresolved_call(name, args, cols)?;
                // a built-in of the name answers, or refuses, for itself
                let listed =
                    || crate::system_catalog::builtin_routines().any(|p| p.1 == name.as_str());
                (is_helper(bare_of(name)) || !listed()).then_some(refused)
            })
    }

    /// The error for a call whose name resolves to nothing, or `None`; see
    /// [`Engine::unresolved_call_in`].
    pub(crate) fn unresolved_call(
        &self,
        lowered: &str,
        args: &[Expr],
        cols: &[ColumnSchema],
    ) -> Option<EngineError> {
        self.unresolved_call_in(lowered, args, cols, &[])
    }

    /// A call given a FROM item's whole row that no function of its name
    /// takes: a function's parameter there must be that row type or one
    /// taking any row. A built-in is judged on one argument only. A SQL/JSON
    /// query call's DEFAULT behaviors are judged here too, before the
    /// statement's aggregates and set-returning calls are taken out of them.
    pub(crate) fn row_taken_by_none(
        &self,
        lowered: &str,
        args: &[Expr],
        cols: &[ColumnSchema],
        rows: &[(String, String)],
    ) -> Option<EngineError> {
        if let Some(refused) = crate::sqljson::refused(lowered, args) {
            return Some(refused);
        }
        const ANY_ROW: [&str; 6] = [
            "record",
            "any",
            "anyelement",
            "anynonarray",
            "anycompatible",
            "anycompatiblenonarray",
        ];
        // a row constructor takes any value, a row too (`ROW(t)` is one field);
        // a name written with its schema is judged by that schema's functions
        if lowered == "row" {
            return None;
        }
        // a name a column takes is that column; a named argument is its value
        let row_of = |a: &Expr| {
            let a = unnamed(a);
            static_arg_type(a, cols).map_or_else(|| row_of(a, rows), |_| None)
        };
        let row_args: Vec<Option<String>> = args.iter().map(row_of).collect();
        if row_args.iter().all(Option::is_none) {
            return None;
        }
        // aggregates too: `sum(t)` is refused as PostgreSQL refuses it
        let builtin = crate::system_catalog::PG_PROC_FUNCS
            .iter()
            .any(|(_, n, ..)| n.eq_ignore_ascii_case(lowered));
        // each argument a row, or its type's oid where its type is known
        let given: Vec<Option<i64>> = (args.iter().zip(&row_args))
            .map(|(a, r)| match r {
                Some(_) => None,
                None => Some(
                    static_arg_type(unnamed(a), cols)
                        .filter(|t| t != "unknown")
                        .and_then(|t| crate::conversions::regtype_name_to_oid(&t))
                        .unwrap_or(0),
                ),
            })
            .collect();
        if builtin && crate::attribute_calls::builtin_takes_args(lowered, &given) {
            return None;
        }
        let cat = self.active_catalog();
        let user = cat.functions_on_path(lowered);
        if (user.is_empty() && !builtin) || !cat.aggregates_on_path(lowered).is_empty() {
            return None;
        }
        let takes = |declared: &str, row: &str| {
            let ty = crate::plpgsql::row_type_name(declared);
            // a table's row type is that table's, named as the row's is
            if row != "record"
                && crate::system_catalog::proc_args::stored_relation(cat, ty).is_some()
            {
                return crate::system_catalog::proc_args::shown_type_word(cat, ty) == row;
            }
            let bare = spg_sql::namespace::bare_of(ty);
            ANY_ROW
                .iter()
                .any(|p| declared.trim().eq_ignore_ascii_case(p))
                || bare.eq_ignore_ascii_case(spg_sql::namespace::bare_of(row))
                // a subquery's row, of no named type, is cast to a row type
                || (row == "record" && crate::plpgsql::row_type(cat, declared).is_some())
        };
        let accepted = user.iter().any(|f| {
            crate::routine_defaults::takes(f, args.len())
                && (args.iter().zip(&row_args).enumerate()).all(|(i, (a, r))| {
                    r.as_ref()
                        .is_none_or(|r| slot_type(f, i, a).is_some_and(|d| takes(&d, r)))
                })
        });
        if accepted {
            return None;
        }
        let types: Option<Vec<String>> = args
            .iter()
            .zip(row_args)
            .map(|(a, r)| {
                let ty = r.or_else(|| static_arg_type(unnamed(a), cols))?;
                Some(match a {
                    Expr::NamedArg { name, .. } => alloc::format!("{name} => {ty}"),
                    _ => ty,
                })
            })
            .collect();
        Some(EngineError::Eval(EvalError::TypeMismatch {
            detail: alloc::format!(
                "function {}({}) does not exist{NO_FUNCTION_HINT}",
                spg_sql::namespace::display_key(crate::eval::written_function_name(lowered)),
                types?.join(", ")
            ),
        }))
    }
}
