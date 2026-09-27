//! Whether the names an expression uses resolve — a SELECT's calls, and
//! the expressions DDL stores (CHECK, DEFAULT, a generated column, an
//! index's predicate and expressions, a policy, a domain's CHECK), which
//! PostgreSQL 18.6 analyses when the DDL runs. SPG stored them unread, so
//! `CHECK (nosuchcol > 0)` was accepted and every later INSERT failed.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::ColumnSchema;

use crate::eval::EvalError;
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

impl Engine {
    /// The error for a call whose name resolves to nothing, or `None`.
    /// Only a call whose argument types are all known is refused, so the
    /// message can name them as PostgreSQL does.
    pub(crate) fn unresolved_call(
        &self,
        lowered: &str,
        args: &[Expr],
        cols: &[ColumnSchema],
    ) -> Option<EngineError> {
        let cat = self.active_catalog();
        if crate::eval::arity::KNOWN_FUNCTION_NAMES
            .binary_search(&lowered)
            .is_ok()
        {
            return None;
        }
        // Everything else a call can resolve to, none of which the
        // dispatch table describes: a user function, an aggregate,
        // a window function, a table function, a type's
        // constructor. Asking the catalog is cheap and asking it
        // here keeps the refusal to names nothing at all answers.
        if cat
            .functions()
            .values()
            .any(|f| f.name.eq_ignore_ascii_case(lowered))
        {
            return None;
        }
        if crate::aggregate::is_aggregate_name(lowered) {
            return None;
        }
        // An EXTENSION's function exists only once the extension
        // is installed, which is exactly what PostgreSQL says too.
        // The table is derived on an engine with none installed, so
        // every pg_trgm and uuid-ossp name reads as unknown there;
        // here the catalog knows.
        if let Some(ext) = crate::extension::supplying_extension(lowered)
            && cat.extensions().keys().any(|k| k.eq_ignore_ascii_case(ext))
        {
            return None;
        }
        // The clock family never reaches the scalar dispatch either:
        // `preprocess` folds `now()` and its siblings to an instant
        // before anything dispatches, so the probe that built the
        // table calls those names unknown too. Asked of the folder.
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
        // A set-returning call never reaches the scalar dispatch —
        // the SRF machinery expands it — so the probe that built
        // the table calls it unknown. `unnest`, `generate_series`
        // and the jsonb element family are all here.
        if top_level_srf_kind(&Expr::FunctionCall {
            name: String::from(lowered),
            args: args.to_vec(),
            syntax: spg_sql::ast::CallSyntax::Written,
        })
        .is_some()
        {
            return None;
        }
        let mut types: Vec<alloc::string::String> = Vec::new();
        for a in args {
            let Some(t) = static_arg_type(a, cols) else {
                types.clear();
                break;
            };
            types.push(t);
        }
        if types.len() != args.len() {
            return None;
        }
        Some(EngineError::Eval(EvalError::TypeMismatch {
            detail: alloc::format!("function {lowered}({}) does not exist", types.join(", ")),
        }))
    }

    /// `check_expr_names` over the columns of `table`, when it exists; a
    /// missing table is refused by the statement's own lookup.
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

    /// Refuse a stored expression naming a column or a function that does
    /// not exist, with PostgreSQL's sentences.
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
                    Expr::FunctionCall { name, args, .. } => {
                        let args: Vec<Expr> = args.clone();
                        found = self.unresolved_call(&name.to_ascii_lowercase(), &args, cols);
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

/// The expressions a column list and its table constraints store, with
/// what each may name.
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
