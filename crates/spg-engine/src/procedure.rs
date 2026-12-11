//! `CALL`, and what tells a procedure from a function: a [`FunctionDef`]
//! returning `PROCEDURE`, which `CALL` runs and an expression may not call.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, Literal, SelectItem, SelectStatement};
use spg_storage::{FunctionDef, Value};

use crate::{CancelToken, Engine, EngineError, QueryResult};

mod outputs;

pub(crate) use outputs::{call_slot_decls, call_slots, out_slots, writable_targets};

pub(crate) const PROCEDURE: &str = "PROCEDURE";

pub(crate) fn is_procedure(f: &FunctionDef) -> bool {
    f.returns == PROCEDURE
}

/// A refusal for naming a procedure where a function goes, the reverse, or
/// a trigger on the wrong kind of relation (42809 wrong_object_type).
pub(crate) fn names_the_wrong_kind(msg: &str) -> bool {
    [
        " is not a procedure",
        " is not a function",
        ") is a procedure\n",
        "cannot change routine kind",
        "Tables cannot have INSTEAD OF triggers",
        "Views cannot have row-level BEFORE or AFTER triggers",
    ]
    .iter()
    .any(|w| msg.contains(w))
}

/// What `CREATE [OR REPLACE]` may not do to a routine already there: make a
/// second of the same signature, or turn a function into a procedure.
pub(crate) fn refuse_replacing(
    cat: &spg_storage::Catalog,
    def: &FunctionDef,
    or_replace: bool,
) -> Result<(), EngineError> {
    let key = spg_storage::function_signature_key(&def.name, &def.args_repr);
    let Some(old) = cat.function_by_key(&key) else {
        return Ok(());
    };
    let kind = |f| {
        if is_procedure(f) {
            "procedure"
        } else {
            "function"
        }
    };
    Err(EngineError::Unsupported(if !or_replace {
        alloc::format!(
            "function \"{}\" already exists with same argument types",
            old.bare_name()
        )
    } else if kind(old) != kind(def) {
        alloc::format!(
            "cannot change routine kind\nDETAIL:  \"{}\" is a {}.",
            old.bare_name(),
            kind(old)
        )
    } else {
        return Ok(());
    }))
}

/// `pg_get_functiondef` of a procedure: no RETURNS line, every argument
/// with its mode, the body between `$procedure$`.
pub(crate) fn render_procedure_def(
    cat: &spg_storage::Catalog,
    f: &FunctionDef,
    args: &str,
    attr_line: &str,
) -> String {
    let args: Vec<String> = args
        .split(", ")
        .filter(|a| !a.is_empty())
        .map(|a| match a.split_once(' ') {
            Some((m, _)) if ["OUT", "INOUT", "VARIADIC"].contains(&m) => String::from(a),
            _ => alloc::format!("IN {a}"),
        })
        .collect();
    alloc::format!(
        "CREATE OR REPLACE PROCEDURE {}.{}({})\n LANGUAGE {}\n{attr_line}{}\n",
        spg_sql::keywords::quote(f.schema()),
        spg_sql::keywords::quote(f.bare_name()),
        crate::routine_defaults::listed_with_defaults(f, &args.join(", ")),
        f.language,
        crate::ddl::routine_text::body_clause(cat, f, "procedure"),
    )
}

/// PostgreSQL's refusal of `SELECT p(…)` for a procedure `p`.
pub(crate) fn called_as_function(name: &str, types: &[&str]) -> String {
    alloc::format!(
        "{name}({}) is a procedure\nHINT:  To call a procedure, use CALL.",
        types.join(", ")
    )
}

pub(crate) fn input_types(f: &FunctionDef) -> Vec<String> {
    spg_storage::function_arg_types(&spg_storage::signature::input_args(&f.args_repr))
}

/// The routine `CALL name(values)` means among `routines`: of the ones
/// taking that many arguments, the only one, or the one whose declared
/// types the values have exactly.
fn pick<'f>(routines: &'f [FunctionDef], values: &[Value<'static>]) -> Option<&'f FunctionDef> {
    let fits: Vec<&FunctionDef> = routines
        .iter()
        .filter(|f| crate::routine_defaults::takes(f, values.len()))
        .collect();
    if let [one] = fits.as_slice() {
        return Some(one);
    }
    fits.into_iter().find(|f| {
        input_types(f).iter().zip(values).all(|(d, v)| {
            crate::conversions::type_name_to_data_type(d).is_some_and(|t| v.data_type() == Some(t))
        })
    })
}

/// An argument's type as PostgreSQL names it in a call's error: a quoted
/// literal (or NULL) has none yet, so it is `unknown`.
fn shown_type(arg: &Expr, v: &Value<'static>) -> String {
    match (arg, v.data_type()) {
        (Expr::Literal(Literal::String(_) | Literal::Null), _) | (_, None) => {
            String::from("unknown")
        }
        (_, Some(t)) => crate::conversions::pg_type_name_for_error(t),
    }
}

/// PG's refusal of a CALL whose SQL body answered no row for its OUT
/// parameters.
fn null_record() -> EngineError {
    EngineError::Raised {
        sqlstate: alloc::borrow::Cow::Borrowed("XX000"),
        message: String::from("procedure returned null record"),
    }
}

impl Engine {
    pub(crate) fn exec_call(
        &mut self,
        name: &str,
        args: &[Expr],
    ) -> Result<QueryResult, EngineError> {
        let routines: Vec<FunctionDef> = self
            .active_catalog()
            .functions_on_path(name)
            .into_iter()
            .cloned()
            .collect();
        let args = crate::routine_defaults::in_declared_order(&routines, args);
        let args = outputs::without_out_arguments(&routines, args);
        if let Some(detail) = self.call_schema_denied(name) {
            return Err(EngineError::Eval(crate::eval::EvalError::TypeMismatch {
                detail,
            }));
        }
        let named = args.iter().any(|a| matches!(a, Expr::NamedArg { .. }));
        // the refusal comes before the arguments are evaluated: `CALL p(1/0)`
        // is refused, not divided, when the arity alone names the procedure
        let by_arity: Vec<&FunctionDef> = routines
            .iter()
            .filter(|f| crate::routine_defaults::takes(f, args.len()))
            .collect();
        if let [one] = by_arity.as_slice()
            && is_procedure(one)
            && !named
        {
            self.require_execute(one)?;
        }
        // a name no parameter has stays named: no procedure matches it
        let unnamed: Vec<Expr> = args
            .iter()
            .map(|a| match a {
                Expr::NamedArg { expr, .. } => (**expr).clone(),
                a => a.clone(),
            })
            .collect();
        let values = self.argument_values(&unnamed)?;
        let shown = spg_sql::namespace::display_key(name);
        let types: Vec<String> = args
            .iter()
            .zip(&unnamed)
            .zip(&values)
            .map(|((a, u), v)| match a {
                Expr::NamedArg { name, .. } => alloc::format!("{name} => {}", shown_type(u, v)),
                _ => shown_type(u, v),
            })
            .collect();
        let Some(def) = pick(&routines, &values).filter(|_| !named) else {
            return Err(EngineError::Unsupported(alloc::format!(
                "procedure {shown}({}) does not exist\nHINT:  No procedure matches the given \
                 name and argument types. You might need to add explicit type casts.",
                types.join(", ")
            )));
        };
        if !is_procedure(def) {
            return Err(EngineError::Unsupported(alloc::format!(
                "{shown}({}) is not a procedure\nHINT:  To call a function, use SELECT.",
                types.join(", ")
            )));
        }
        self.require_execute(def)?;
        let def = def.clone();
        let declared = input_types(&def);
        let mut args = args;
        while let Some(d) = crate::routine_defaults::default_of(&def, args.len()) {
            args.push(d);
        }
        // the arguments as the declared types: `CALL p('5')` into an integer
        let cast: Vec<Expr> = args
            .into_iter()
            .zip(&declared)
            .map(|(a, t)| Expr::Cast {
                expr: alloc::boxed::Box::new(a),
                target: crate::eval::declared_return_cast_target(t),
            })
            .collect();
        let values = self.argument_values(&cast)?;
        let names =
            spg_storage::function_arg_names(&spg_storage::signature::input_args(&def.args_repr));
        if def.language.eq_ignore_ascii_case("plpgsql") {
            return self.call_plpgsql_procedure(&def, values);
        }
        self.call_sql_procedure(&def, &names, &declared, &values)
    }

    /// A CALL whose name is written with a schema the role may not use.
    fn call_schema_denied(&self, name: &str) -> Option<String> {
        let schema = spg_sql::namespace::schema_of(name);
        if schema.is_empty() || !self.active_catalog().schema_exists(schema) {
            return None;
        }
        self.usage_denied(name)
    }

    /// A CALL of a procedure the role holds no EXECUTE on, directly or
    /// through a role it belongs to.
    fn require_execute(&self, def: &FunctionDef) -> Result<(), EngineError> {
        if self.is_superuser() {
            return Ok(());
        }
        let roles = self.effective_users().effective_roles(self.current_role());
        if crate::acl::function_privs(def, &roles) & spg_storage::priv_bits::EXECUTE != 0 {
            return Ok(());
        }
        Err(EngineError::Raised {
            sqlstate: alloc::borrow::Cow::Borrowed("42501"),
            message: alloc::format!("permission denied for procedure {}", def.bare_name()),
        })
    }

    /// The arguments' values, through the whole evaluator: a no-FROM SELECT.
    fn argument_values(&self, args: &[Expr]) -> Result<Vec<Value<'static>>, EngineError> {
        if args.is_empty() {
            return Ok(Vec::new());
        }
        let probe = SelectStatement {
            items: args
                .iter()
                .map(|e| SelectItem::Expr {
                    expr: e.clone(),
                    alias: None,
                })
                .collect(),
            ..Default::default()
        };
        match self.exec_select_cancel(&probe, CancelToken::none())? {
            QueryResult::Rows { rows, .. } => Ok(rows
                .into_iter()
                .next()
                .map(|r| r.values)
                .unwrap_or_default()),
            _ => Ok(Vec::new()),
        }
    }

    /// A `LANGUAGE sql` body: each statement run in turn with the
    /// arguments bound, and none of it kept when one fails.
    fn call_sql_procedure(
        &mut self,
        def: &FunctionDef,
        names: &[String],
        declared: &[String],
        values: &[Value<'static>],
    ) -> Result<QueryResult, EngineError> {
        let _stored = crate::replay_mode::running_stored(def.older_release);
        let own = self.active_catalog().temp_name_for("");
        crate::temp_numbers::body_refused(def, own.as_deref(), |sqlstate, message| {
            EngineError::Raised { sqlstate, message }
        })?;
        let types =
            crate::fn_body::reading::body_types(def, crate::fn_body::reading::Path::Session(self));
        let body = spg_sql::parser::parse_stored_statements_reading(&def.body, &types)
            .map_err(|e| EngineError::Unsupported(alloc::format!("{e}")))?;
        let mut last = None;
        let routine: Vec<(String, String)> = names
            .iter()
            .cloned()
            .zip(declared.iter().cloned())
            .collect();
        let label = spg_sql::namespace::relname(&def.name);
        for (i, mut stmt) in body.into_iter().enumerate() {
            self.refuse_duplicate_names_in_body(&stmt)?;
            crate::routine_qualified::for_call(self.active_catalog(), &mut stmt, label, names);
            let ran = crate::substitute::substitute_arguments(&mut stmt, values, &routine)
                .and_then(|()| self.execute_stmt_with_cancel(stmt, CancelToken::none()));
            if let Ok(r) = &ran {
                last = Some(r.clone());
            }
            if let Err(e) = ran {
                self.set_error_context(alloc::format!(
                    "SQL function \"{}\" statement {}",
                    def.bare_name(),
                    i + 1
                ));
                return Err(e);
            }
        }
        // the OUT values are the last statement's row
        if !out_slots(def).is_empty() {
            let Some(QueryResult::Rows { rows, .. }) = last else {
                return Err(null_record());
            };
            let row = rows.into_iter().next().ok_or_else(null_record)?;
            return self.out_row(def, row.values);
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: self.catalog_change_is_committed(),
        })
    }

    /// A `LANGUAGE plpgsql` body: the DO-block interpreter, inside an outer
    /// block that declares the arguments.
    fn call_plpgsql_procedure(
        &mut self,
        def: &FunctionDef,
        values: Vec<Value<'static>>,
    ) -> Result<QueryResult, EngineError> {
        let _stored = crate::replay_mode::running_stored(def.older_release);
        let outer = crate::plpgsql::with_arguments(
            def,
            values.clone(),
            crate::fn_body::reading::Path::Session(self),
        )?;
        let label = crate::plpgsql::routine_label(def);
        if out_slots(def).is_empty() {
            let source = crate::triggers::moved_path::Source::Wrapped(def.body.trim_end());
            return self.exec_do_block(outer, source, &label);
        }
        self.call_plpgsql_with_outputs(def, &values, outer, &label)
    }
}
