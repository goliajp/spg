//! Whether the names an expression uses resolve — a SELECT's calls, and the expressions DDL stores
//! (CHECK, DEFAULT, a generated column, an index's predicate and expressions, a policy, a domain's
//! CHECK), which PostgreSQL 18.6 analyses when the DDL runs. SPG stored them unread, so
//! `CHECK (nosuchcol > 0)` was accepted and every later INSERT failed.

use crate::eval::NO_FUNCTION_HINT;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::ColumnSchema;

use crate::conversions::{column_type_to_data_type as to_data, pg_type_name_for_error};
use crate::eval::EvalError;
use crate::eval::functions::info_schema_helpers;
use crate::select::{static_arg_type, top_level_srf_kind};
use crate::{Engine, EngineError};

/// Where a stored expression sits, which decides what it may name.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    /// May name the table's columns.
    Row,
    /// A DEFAULT: may name no column.
    Default,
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

impl Engine {
    /// The error for a call whose name resolves to nothing, or `None`. Only a call whose argument
    /// types are all known is refused, so the message can name them as PostgreSQL does. `rows`
    /// gives the row type of each FROM item a bare name may stand for (`nosuch(t)` names `t`'s).
    pub(crate) fn unresolved_call_in(
        &self,
        lowered: &str,
        args: &[Expr],
        cols: &[ColumnSchema],
        rows: &[(String, String)],
    ) -> Option<EngineError> {
        let cat = self.active_catalog();
        if let Some(helper) = info_schema_helpers::reached(Some(cat), lowered) {
            let types = call_types(args, cols, rows)?;
            return info_schema_helpers::refused(helper, lowered, &types).map(EngineError::Eval);
        }
        if let core::ops::ControlFlow::Break(answer) =
            self.unresolved_qualified(lowered, args, cols)
        {
            return answer;
        }
        if let Some(refused) = self.row_taken_by_none(lowered, args, cols, rows) {
            return Some(refused);
        }
        if crate::eval::arity::KNOWN_FUNCTION_NAMES
            .binary_search(&lowered)
            .is_ok()
            || crate::writing_calls::large_objects::returns(lowered, args.len()).is_some()
            || crate::eval::answered_before_dispatch(lowered)
        {
            return None;
        }
        // Everything else a call can resolve to, none of which the dispatch table describes: a user
        // function, an aggregate, a window function, a table function, a type's constructor. Asking
        // the catalog is cheap, and asking it here refuses only the names nothing answers.
        if !cat.functions_on_path(lowered).is_empty() || crate::range_user::constructs(cat, lowered)
        {
            return None;
        }
        if crate::aggregate::is_aggregate_name(lowered) {
            return None;
        }
        // the function behind a built-in operator (`int4pl`, `int4um`)
        let behind = match args.len() {
            2 => crate::system_catalog::operator_functions(lowered)
                .next()
                .is_some(),
            1 => crate::system_catalog::prefix_operator_functions(lowered)
                .next()
                .is_some(),
            _ => false,
        };
        if behind {
            return None;
        }
        // An EXTENSION's function exists only once the extension is installed, which is exactly
        // what PostgreSQL says too. The table is derived on an engine with none installed, so every
        // pg_trgm and uuid-ossp name reads as unknown there; here the catalog knows.
        if let Some(ext) = crate::extension::supplying_extension(lowered)
            && cat.extensions().keys().any(|k| k.eq_ignore_ascii_case(ext))
        {
            return None;
        }
        // The clock family never reaches the scalar dispatch either: `preprocess` folds `now()` and
        // its siblings to an instant before anything dispatches, so the probe that built the table
        // calls those names unknown too. Asked of the folder.
        if crate::clock::folds_clock_call(
            &Expr::FunctionCall {
                name: String::from(lowered),
                args: args.to_vec(),
                syntax: spg_sql::ast::CallSyntax::Written,
            },
            self.sess().speaks_mysql,
        ) {
            return None;
        }
        // A set-returning call never reaches the scalar dispatch — the SRF machinery expands it —
        // so the probe that built the table calls it unknown. `unnest`, `generate_series` and the
        // jsonb element family are all here.
        if top_level_srf_kind(&Expr::FunctionCall {
            name: String::from(lowered),
            args: args.to_vec(),
            syntax: spg_sql::ast::CallSyntax::Written,
        })
        .is_some()
            || crate::table_fn_shape::returns_set(lowered)
        {
            return None;
        }
        let types = call_types(args, cols, rows)?;
        Some(EngineError::Eval(EvalError::TypeMismatch {
            detail: alloc::format!(
                "function {}({}) does not exist{NO_FUNCTION_HINT}",
                spg_sql::namespace::display_key(crate::eval::written_function_name(lowered)),
                types.join(", ")
            ),
        }))
    }

    /// The name to report when `raw` is a type name that resolves to
    /// nothing; `None` when it resolves, or is a shape this does not judge
    /// (`TABLE (…)`, `%TYPE`, a multi-word or modified built-in name).
    pub(crate) fn unknown_type_name(&self, raw: &str) -> Option<String> {
        let t = raw.trim();
        let t = t
            .get(..6)
            .filter(|p| p.eq_ignore_ascii_case("setof "))
            .map_or(t, |_| t[6..].trim_start());
        let written = t;
        // `int[]`, `int[3]`, `int[][]`.
        let mut t = t;
        while let Some(open) = t.strip_suffix(']').and_then(|u| u.rfind('[')) {
            t = t[..open].trim_end();
        }
        if t.is_empty() || t.contains([' ', '(', ')', '%', '"']) {
            return None;
        }
        let bare = t.rsplit('.').next().unwrap_or(t);
        // of the pseudo-types only record and cstring have an array type
        if t.len() < written.len()
            && crate::routine_pseudo::pseudo(&bare.to_ascii_lowercase())
            && !matches!(bare.to_ascii_lowercase().as_str(), "record" | "cstring")
        {
            return Some(String::from(written));
        }
        let cat = self.active_catalog();
        // a built-in written with a schema other than pg_catalog names that schema's type
        let schema = t.len().checked_sub(bare.len() + 1).map(|n| &t[..n]);
        let builtin = (crate::conversions::type_name_to_data_type(bare).is_some()
            || crate::system_catalog::builtin_type_oid(&bare.to_ascii_lowercase()).is_some()
            || crate::conversions::pseudo_type(bare).is_some()
            || ["void", "trigger", "event_trigger"]
                .iter()
                .any(|p| p.eq_ignore_ascii_case(bare)))
            && schema.is_none_or(|s| s.eq_ignore_ascii_case("pg_catalog"));
        let known = builtin
            || spg_sql::namespace::is_extension_type(bare)
            || cat
                .user_type_key(&spg_sql::namespace::written_key_from_text(t))
                .is_some()
            || crate::system_catalog::row_types::row_type_key(cat, t).is_some();
        (!known).then(|| String::from(written))
    }

    /// `CREATE FUNCTION`'s argument and return types, in PostgreSQL 18.6's order and its two
    /// spellings (the argument unquoted, the return type quoted).
    pub(crate) fn check_function_types(
        &self,
        s: &spg_sql::ast::CreateFunctionStatement,
    ) -> Result<(), EngineError> {
        for a in &s.args {
            if let spg_sql::ast::FunctionArgType::Raw(raw) = &a.ty
                && let Some(t) = self.unknown_type_name(raw)
            {
                return Err(EngineError::Unsupported(alloc::format!(
                    "type {t} does not exist"
                )));
            }
        }
        if let spg_sql::ast::FunctionReturn::Other(raw) = &s.returns
            && let Some(t) = self.unknown_type_name(raw)
        {
            return Err(EngineError::Unsupported(alloc::format!(
                "type \"{t}\" does not exist"
            )));
        }
        for a in &s.args {
            match &a.ty {
                spg_sql::ast::FunctionArgType::Raw(raw) => self.require_written_type_usage(raw)?,
                spg_sql::ast::FunctionArgType::Typed(t) => {
                    self.require_data_type_usage(to_data(*t))?
                }
            }
        }
        match &s.returns {
            spg_sql::ast::FunctionReturn::Other(raw) => self.require_written_type_usage(raw)?,
            spg_sql::ast::FunctionReturn::Type(t) => self.require_data_type_usage(to_data(*t))?,
            _ => {}
        }
        crate::routine_pseudo::check(s)
    }

    /// `check_expr_names` over `table`'s columns when it exists (else its own lookup refuses).
    pub(crate) fn check_table_expr(
        &self,
        table: &str,
        e: &Expr,
        place: Place,
    ) -> Result<(), EngineError> {
        let Some(t) = self.active_catalog().get(table) else {
            return Ok(());
        };
        let cols = t.schema().columns.clone();
        self.check_expr_names(e, &cols, place)
    }

    /// Refuse a stored expression naming a missing column or function, in PostgreSQL's words.
    pub(crate) fn check_expr_names(
        &self,
        e: &Expr,
        cols: &[ColumnSchema],
        place: Place,
    ) -> Result<(), EngineError> {
        let mut e = e.clone();
        let mut found: Option<EngineError> = None;
        let _ = e.for_each_node_mut::<EngineError>(
            &mut |n| {
                if found.is_some() {
                    return Ok(());
                }
                match n {
                    Expr::Column(_) if place == Place::Default => {
                        found = Some(EngineError::Unsupported(String::from(
                            "cannot use column reference in DEFAULT expression",
                        )));
                    }
                    Expr::Column(c)
                        if !cols.iter().any(|k| k.name.eq_ignore_ascii_case(&c.name)) =>
                    {
                        found = Some(EngineError::Unsupported(alloc::format!(
                            "column \"{}\" does not exist",
                            c.name
                        )));
                    }
                    Expr::FunctionCall { name, args, syntax } => {
                        let args: Vec<Expr> = args.clone();
                        let name = crate::catalog_named::called_name(name, *syntax);
                        found = self.unresolved_call(&name, &args, cols);
                    }
                    _ => {}
                }
                Ok(())
            },
            &mut |_| Ok(()),
        );
        found.map_or(Ok(()), Err)
    }
}

/// The expressions a column list and its table constraints store, with what each may name.
pub(crate) fn stored_exprs_of(
    columns: &[spg_sql::ast::ColumnDef],
    constraints: &[spg_sql::ast::TableConstraint],
) -> Vec<(Expr, Place)> {
    let mut out = Vec::new();
    for c in columns {
        if let Some(d) = &c.default {
            out.push((d.clone(), Place::Default));
        }
        if let Some(k) = &c.check {
            out.push((k.clone(), Place::Row));
        }
        if let Some(g) = &c.generated_stored_expr {
            out.push(((**g).clone(), Place::Row));
        }
    }
    for tc in constraints {
        if let spg_sql::ast::TableConstraint::Check { expr, .. } = tc {
            out.push((expr.clone(), Place::Row));
        }
    }
    out
}
