//! A set-returning user function's rows.

use super::*;
use crate::default_text::{user_call_args, user_resolve::Reached};
use alloc::sync::Arc;
use core::sync::atomic::Ordering::Relaxed;

impl Engine {
    /// v7.39 (read01 round 67) — the set-returning core, on already-evaluated
    /// arguments. Shared by the FROM position and the target-list expansion, so
    /// a function cannot behave differently depending on where it is called.
    pub(crate) fn setof_rows_of(
        &self,
        name: &str,
        args: (&[spg_sql::ast::Expr], &[ColumnSchema]),
        arg_values: &[Value<'static>],
        alias: Option<&str>,
    ) -> Result<(alloc::vec::Vec<Row<'static>>, alloc::vec::Vec<ColumnSchema>), EngineError> {
        let def = self.called_function(name, args, arg_values)?;
        // from here on the name is what a column is called after
        let name = spg_sql::namespace::bare_of(name);
        let (mut rows, cols) = match self.body_engine(def) {
            Some(e) => e.set_rows(def, name, arg_values, alias),
            None => self.set_rows(def, name, arg_values, alias),
        }?;
        // a row's fields are each a value of its own once out of the row
        for v in rows.iter_mut().flat_map(|r| r.values.iter_mut()) {
            *v = eval::record_tz::untag(core::mem::replace(v, Value::Null));
        }
        Ok((rows, cols))
    }

    /// The user function a call of `name` in FROM reaches with the arguments
    /// `args`, which read `cols` and have the values `arg_values`, refused
    /// where the role may not call it.
    pub(crate) fn called_function(
        &self,
        name: &str,
        (args, cols): (&[spg_sql::ast::Expr], &[ColumnSchema]),
        arg_values: &[Value<'static>],
    ) -> Result<&spg_storage::FunctionDef, EngineError> {
        let cat = self.active_catalog();
        let arity = |f: &&spg_storage::FunctionDef| {
            spg_storage::function_arg_types(&spg_storage::signature::input_args(&f.args_repr)).len()
                == arg_values.len()
        };
        let mut taking = cat.functions_on_path(name).into_iter().filter(arity);
        let def = match (taking.next(), taking.next()) {
            // several of that many arguments: the one their types choose,
            // their values' where those are not told before the call runs
            (Some(first), Some(_)) => {
                let by_types = match user_call_args::reach(cat, name, args, cols) {
                    Some((_, Ok(Reached::User(def, _)))) => Some(def),
                    _ => eval::functions::user_call::resolve_overload(cat, name, arg_values, false)
                        .unwrap_or(None),
                };
                by_types.filter(arity).or(Some(first))
            }
            (one, _) => one,
        }
        .ok_or_else(|| {
            EngineError::Unsupported(alloc::format!(
                "function {} does not exist with {} argument(s)",
                spg_sql::namespace::bare_of(name),
                arg_values.len()
            ))
        })?;
        match self.function_denied(def) {
            Some(detail) => Err(EngineError::Eval(EvalError::TypeMismatch { detail })),
            None => Ok(def),
        }
    }

    /// The rows of `def`, called as `name`, which the caller may.
    fn set_rows(
        &self,
        def: &spg_storage::FunctionDef,
        name: &str,
        arg_values: &[Value<'static>],
        alias: Option<&str>,
    ) -> Result<(alloc::vec::Vec<Row<'static>>, alloc::vec::Vec<ColumnSchema>), EngineError> {
        let cat = self.active_catalog();
        let declared = def.returns.trim().to_string();
        let upper = declared.to_ascii_uppercase();
        if !upper.starts_with("SETOF") && !upper.starts_with("TABLE(") {
            return Err(EngineError::Unsupported(alloc::format!(
                "function {name}() does not return a set — it cannot be used in FROM"
            )));
        }

        // one that writes runs where the engine is writable: the host runs
        // the statement there, the call first (`writing_calls::from_items`)
        if crate::writing_calls::writes_in(cat, def)
            || crate::writing_calls::sql_bodies::as_plpgsql_setof(def).is_some()
        {
            let def = alloc::boxed::Box::new(def.clone());
            let args = arg_values.to_vec();
            return Err(EngineError::Eval(eval::EvalError::WritingCall {
                def,
                args,
            }));
        }
        // `SETOF t` of a row type: the set's columns are t's fields
        let row_type = upper.starts_with("SETOF ").then(|| declared[6..].trim());
        let row_type = row_type
            .and_then(|ty| Some((ty, crate::plpgsql::row_types::stored_row_type(cat, ty)?)));
        let fields = |comp: &spg_storage::CompositeDef| -> alloc::vec::Vec<ColumnSchema> {
            let field = |(n, t): &(String, DataType)| ColumnSchema::new(n.clone(), *t, true);
            comp.fields.iter().map(field).collect()
        };
        // a plpgsql SETOF body builds its rows with RETURN NEXT / RETURN
        // QUERY; the interpreter collects them
        if def.language.eq_ignore_ascii_case("plpgsql") {
            let mut out_rows = self
                .call_plpgsql_setof_fn(def, arg_values)
                .map_err(EngineError::Eval)?;
            let Some((ty, comp)) = &row_type else {
                let mut cols = setof_column_shape(&declared, name, alias, out_rows.first());
                // with OUT parameters, the set's columns are named after them
                let outs = crate::plpgsql::out_params(def);
                if !outs.is_empty() && !upper.starts_with("TABLE(") {
                    let ty = |i: usize| out_rows.first().and_then(|r| r.get(i)?.data_type());
                    let column = |(i, (n, _, _)): (usize, &(String, String, bool))| {
                        ColumnSchema::new(n.clone(), ty(i).unwrap_or(DataType::Text), true)
                    };
                    cols = outs.iter().enumerate().map(column).collect();
                }
                return Ok((out_rows.into_iter().map(Row::new).collect(), cols));
            };
            // a row RETURN NEXT gave whole is its fields, in t's order
            for row in &mut out_rows {
                if let [v] = row.as_slice()
                    && let Some(Ok(Value::Composite(f))) =
                        crate::plpgsql::as_composite(cat, ty, v.clone())
                {
                    *row = f.into_iter().map(|(_, v)| v).collect();
                }
            }
            let cols = fields(comp);
            let rows = out_rows.into_iter().map(Row::new).collect();
            return Ok((rows, cols));
        }
        let arg_names =
            spg_storage::function_arg_names(&spg_storage::signature::input_args(&def.args_repr));
        let own = self.active_catalog().temp_name_for("");
        crate::temp_numbers::body_refused(def, own.as_deref(), |sqlstate, message| {
            EngineError::Raised { sqlstate, message }
        })?;
        // a body of several queries runs those before the last first
        let several =
            crate::fn_body::several::split(def, crate::fn_body::reading::Path::Session(self));
        if let Some((earlier, _)) = &several {
            self.run_earlier_queries(def, earlier, &arg_names, arg_values)
                .map_err(EngineError::Eval)?;
        }
        // an error of the last of several statements says which it was
        let whole = def;
        let last_of = |e: EngineError| {
            let e = crate::plpgsql::errors::engine_to_eval(e);
            let e = match &several {
                Some((earlier, _)) => {
                    crate::fn_body::several::in_statement(e, whole, earlier.len() + 1)
                }
                None => e,
            };
            let no_args = arg_values.is_empty();
            EngineError::Eval(crate::eval::functions::sql_frame::frame(whole, no_args, e))
        };
        let def: &spg_storage::FunctionDef = several.as_ref().map_or(def, |(_, last)| last);
        let body = def.body.trim().trim_end_matches(';');
        let path = crate::fn_body::reading::Path::Session(self);
        let stmt = crate::fn_body::reading::parse_body(body, def, path).map_err(|e| {
            EngineError::Unsupported(alloc::format!("function {name} body does not parse: {e}"))
        })?;
        let spg_sql::ast::Statement::Select(body_select) = stmt else {
            return Err(EngineError::Unsupported(alloc::format!(
                "function {name}(): a set-returning body must be a SELECT"
            )));
        };
        self.refuse_duplicate_names_in_query(&body_select)?;
        let bound = crate::eval::bind_user_fn_args(
            self.active_catalog(),
            &body_select,
            def,
            &arg_names,
            arg_values,
        )
        .map_err(EngineError::Eval)?;
        let out = self
            .exec_select_cancel(&bound, crate::stmt_deadline::token())
            .map_err(last_of)?;
        let QueryResult::Rows { columns, rows } = out else {
            return Ok((alloc::vec::Vec::new(), alloc::vec::Vec::new()));
        };
        // Name the columns from the DECLARED shape — the same rule the plpgsql
        // path above uses, so a body's language cannot change the row shape.
        let cols = match row_type {
            Some((_, comp)) => fields(&comp),
            None => setof_column_shape_from(&declared, name, alias, &columns),
        };
        Ok((rows, cols))
    }

    /// The engine `def`'s body runs on where it is not this one: a SECURITY
    /// DEFINER function's as its owner, and out of a view's body any one's as
    /// the role reading the view, whose owner's rights end at the call.
    pub(crate) fn body_engine(&self, def: &spg_storage::FunctionDef) -> Option<Engine> {
        let role = self.current_role();
        let owner = def.owner.as_deref().unwrap_or(crate::session::LOGIN_ROLE);
        let runs_as = if def.security_definer { owner } else { role };
        let in_view = self.view_body_owner().is_some() && !self.is_superuser();
        if runs_as == role && !in_view {
            return None;
        }
        // a VOLATILE one sees what the statement has written so far
        let volatile = u32::from(def.volatility == spg_storage::FN_VOLATILE);
        self.stmt.volatile_calls.fetch_add(volatile, Relaxed);
        let mut e = self.cte_engine(self.active_catalog().clone(), Some(runs_as));
        self.stmt.volatile_calls.fetch_sub(volatile, Relaxed);
        e.sess_mut().prepared_statements = Arc::clone(&self.sess().prepared_statements);
        let params = &mut e.sess_mut().session_params;
        params.remove(crate::session::VIEW_OWNER_KEY);
        Some(e)
    }

    /// Whether a user function of that name returns a set (`SETOF`, `TABLE`).
    pub(crate) fn returns_a_set(&self, name: &str) -> bool {
        self.active_catalog()
            .functions_on_path(name)
            .iter()
            .any(|f| {
                let r = f.returns.trim().to_ascii_uppercase();
                r.starts_with("SETOF") || r.starts_with("TABLE(")
            })
    }

    /// A function that returns no set, in FROM: one row of its value, named
    /// after the function or the item's alias; a row value is its fields.
    pub(crate) fn scalar_fn_row(
        &self,
        name: &str,
        args: &[spg_sql::ast::Expr],
        alias: Option<&str>,
    ) -> Result<(alloc::vec::Vec<Row<'static>>, alloc::vec::Vec<ColumnSchema>), EngineError> {
        let call = spg_sql::ast::Expr::FunctionCall {
            name: String::from(name),
            args: args.to_vec(),
            syntax: spg_sql::ast::CallSyntax::Written,
        };
        let empty: alloc::vec::Vec<ColumnSchema> = alloc::vec::Vec::new();
        let ctx = self.ev_ctx(&empty, None);
        let v = eval::eval_expr(&call, &Row::new(alloc::vec::Vec::new()), &ctx)
            .map_err(EngineError::Eval)?;
        let column = |n: &str, v: &Value<'_>| {
            ColumnSchema::new(
                String::from(n),
                v.data_type().unwrap_or(DataType::Text),
                true,
            )
        };
        let (cols, values) = match v {
            Value::Composite(fields) => (
                fields.iter().map(|(n, v)| column(n, v)).collect(),
                fields
                    .into_iter()
                    .map(|(_, v)| eval::record_tz::untag(v))
                    .collect(),
            ),
            v => {
                let n = alias.unwrap_or_else(|| spg_sql::namespace::bare_of(name));
                (alloc::vec![column(n, &v)], alloc::vec![v])
            }
        };
        Ok((alloc::vec![Row::new(values)], cols))
    }
}
