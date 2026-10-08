//! `CALL`, and what tells a procedure from a function.
//!
//! A procedure is a [`FunctionDef`] whose return type is `PROCEDURE`:
//! `CALL` runs it and discards what its body answers, and a call from an
//! expression is refused, as PostgreSQL 18.6 refuses it.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, Literal, SelectItem, SelectStatement};
use spg_storage::{FunctionDef, Value};

use crate::{CancelToken, Engine, EngineError, QueryResult};

pub(crate) const PROCEDURE: &str = "PROCEDURE";

pub(crate) fn is_procedure(f: &FunctionDef) -> bool {
    f.returns == PROCEDURE
}

/// A refusal for naming a procedure where a function goes, or the reverse
/// (42809 wrong_object_type).
pub(crate) fn names_the_wrong_kind(msg: &str) -> bool {
    [
        " is not a procedure",
        " is not a function",
        ") is a procedure\n",
        "cannot change routine kind",
    ]
    .iter()
    .any(|w| msg.contains(w))
}

/// What `CREATE [OR REPLACE]` may not do to a routine already there: make
/// a second one with the same signature, or turn a function into a
/// procedure, or back.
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
pub(crate) fn render_procedure_def(f: &FunctionDef, args: &str, attr_line: &str) -> String {
    let args: Vec<String> = args
        .split(", ")
        .filter(|a| !a.is_empty())
        .map(|a| match a.split_once(' ') {
            Some((m, _)) if ["OUT", "INOUT", "VARIADIC"].contains(&m) => String::from(a),
            _ => alloc::format!("IN {a}"),
        })
        .collect();
    alloc::format!(
        "CREATE OR REPLACE PROCEDURE {}.{}({})\n LANGUAGE {}\n{attr_line}AS $procedure${}$procedure$\n",
        f.schema(),
        f.bare_name(),
        args.join(", "),
        f.language,
        f.body,
    )
}

/// PostgreSQL's refusal of `SELECT p(…)` for a procedure `p`.
pub(crate) fn called_as_function(name: &str, types: &[&str]) -> String {
    alloc::format!(
        "{name}({}) is a procedure\nHINT:  To call a procedure, use CALL.",
        types.join(", ")
    )
}

fn input_types(f: &FunctionDef) -> Vec<String> {
    spg_storage::function_arg_types(&spg_storage::signature::input_args(&f.args_repr))
}

/// The routine `CALL name(values)` means among `routines`: of the ones
/// taking that many arguments, the only one, or the one whose declared
/// types the values have exactly.
fn pick<'f>(routines: &'f [FunctionDef], values: &[Value<'static>]) -> Option<&'f FunctionDef> {
    let fits: Vec<&FunctionDef> = routines
        .iter()
        .filter(|f| input_types(f).len() == values.len())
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
        let args = in_declared_order(&routines, args)?;
        let values = self.argument_values(&args)?;
        let shown = spg_sql::namespace::display_key(name);
        let types: Vec<String> = args
            .iter()
            .zip(&values)
            .map(|(a, v)| shown_type(a, v))
            .collect();
        let Some(def) = pick(&routines, &values) else {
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
        let def = def.clone();
        let declared = input_types(&def);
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
            return self.call_plpgsql_procedure(&def, &names, &declared, values, &types);
        }
        self.call_sql_procedure(&def, &names, &declared, &values)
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
        let body = spg_sql::parser::parse_statements(&def.body)
            .map_err(|e| EngineError::Unsupported(alloc::format!("{e}")))?;
        let routine: Vec<(String, String)> = names
            .iter()
            .cloned()
            .zip(declared.iter().cloned())
            .collect();
        for (i, mut stmt) in body.into_iter().enumerate() {
            let ran = crate::substitute::substitute_arguments(&mut stmt, values, &routine)
                .and_then(|()| self.execute_stmt_with_cancel(stmt, CancelToken::none()));
            if let Err(e) = ran {
                self.set_error_context(alloc::format!(
                    "SQL function \"{}\" statement {}",
                    def.bare_name(),
                    i + 1
                ));
                return Err(e);
            }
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
        names: &[String],
        declared: &[String],
        values: Vec<Value<'static>>,
        types: &[String],
    ) -> Result<QueryResult, EngineError> {
        use spg_sql::ast::{FunctionArgType, PlPgSqlBlock, PlPgSqlDeclare, PlPgSqlStmt};
        let body = spg_sql::parse_function_body(def.body.trim())
            .map_err(|e| EngineError::Unsupported(alloc::format!("{e}")))?;
        let mut declarations = Vec::new();
        for ((name, ty), v) in names.iter().zip(declared).zip(values) {
            if name.is_empty() {
                continue;
            }
            declarations.push(PlPgSqlDeclare {
                name: name.to_ascii_lowercase(),
                ty: FunctionArgType::Raw(ty.clone()),
                default: Some(crate::substitute::value_to_literal_expr_permissive(v)?),
            });
        }
        let outer = PlPgSqlBlock {
            label: None,
            declarations,
            statements: alloc::vec![PlPgSqlStmt::new(spg_sql::ast::PlPgSqlStmtKind::Block(
                alloc::boxed::Box::new(body)
            ))],
            exception_handlers: Vec::new(),
        };
        let routine = alloc::format!(
            "{}({})",
            spg_sql::namespace::bare_of(&def.name),
            types.join(", ")
        );
        self.exec_do_block(outer, &routine)
    }
}

/// A call's arguments in declared order: `name => value` goes to the slot
/// of the parameter it names, in whichever routine of that name declares
/// it.
fn in_declared_order(routines: &[FunctionDef], args: &[Expr]) -> Result<Vec<Expr>, EngineError> {
    if !args.iter().any(|a| matches!(a, Expr::NamedArg { .. })) {
        return Ok(args.to_vec());
    }
    let named = |f: &FunctionDef| {
        spg_storage::function_arg_names(&spg_storage::signature::input_args(&f.args_repr))
    };
    let Some(params) = routines.iter().map(named).find(|ps| {
        args.iter().all(|a| match a {
            Expr::NamedArg { name, .. } => ps.iter().any(|p| p.eq_ignore_ascii_case(name)),
            _ => true,
        })
    }) else {
        return Ok(args.to_vec());
    };
    let mut slots: Vec<Option<Expr>> = alloc::vec![None; params.len()];
    for (i, a) in args.iter().enumerate() {
        let (slot, e) = match a {
            Expr::NamedArg { name, expr } => (
                params.iter().position(|p| p.eq_ignore_ascii_case(name)),
                (**expr).clone(),
            ),
            other => (Some(i), other.clone()),
        };
        match slot.and_then(|s| slots.get_mut(s)) {
            Some(cell @ None) => *cell = Some(e),
            _ => return Ok(args.to_vec()),
        }
    }
    Ok(slots.into_iter().flatten().collect())
}
