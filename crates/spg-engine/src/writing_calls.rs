//! A PL/pgSQL function whose body writes, called from a SELECT: each call
//! runs before the statement, writable, and the statement reads its value.

use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem, Statement};
use spg_storage::{FunctionDef, Value};

use crate::eval::EvalError;
use crate::{CancelToken, Engine, EngineError, triggers};

mod body_scan;
mod correlated;
mod filters;
mod from_items;
pub(crate) mod large_objects;
mod nested;
mod per_row;
mod per_row_dml;
mod per_row_join;
mod returning;
pub(crate) mod sql_bodies;

pub(crate) use body_scan::{block_any, body_writes, names_set_config};
pub(crate) use nested::{as_callers, is_writing_call_error, writes_in};
mod subqueries;
mod undo;
mod values;

/// A function that moves a sequence, or a PL/pgSQL one that writes: only a statement
/// that can write those back may run it.
fn changes_state(cat: &spg_storage::Catalog, f: &FunctionDef) -> bool {
    crate::stmt_sequences::names_sequences(&f.body) || writes_in(cat, f)
}

/// A PL/pgSQL function whose body writes, or a SQL one.
fn writes(f: &FunctionDef) -> bool {
    f.language.eq_ignore_ascii_case("plpgsql")
        && spg_sql::parse_function_body(f.body.trim()).is_ok_and(|b| block_writes(f, &b))
        || sql_bodies::as_plpgsql(f).is_some()
}

/// Whether `f`'s body `block` writes, a large object too.
pub(crate) fn block_writes(f: &FunctionDef, block: &spg_sql::ast::PlPgSqlBlock) -> bool {
    body_writes(block) || large_objects::names_writing(&f.body) || names_set_config(&f.body)
}

impl Engine {
    /// Each call in a SELECT's list to a function whose body writes, run now.
    pub(crate) fn pre_resolve_writing_calls(
        &mut self,
        stmt: &mut Statement,
    ) -> Result<(), EngineError> {
        let s = match stmt {
            // a data-modifying WITH query runs first, the calls after it
            Statement::Select(s) if s.ctes.iter().any(|c| c.body.is_modifying()) => return Ok(()),
            Statement::Select(s) => s,
            // an INSERT's source, run before its rows are written
            Statement::Insert(i) => match i.select_source.as_deref_mut() {
                Some(s) => s,
                None => return Ok(()),
            },
            _ => return Ok(()),
        };
        self.resolve_select_writing_calls(s)
    }

    /// Each call in `s`, a subquery's first, to a function that writes, run.
    pub(crate) fn resolve_select_writing_calls(
        &mut self,
        s: &mut spg_sql::ast::SelectStatement,
    ) -> Result<(), EngineError> {
        self.resolve_writing_calls_in_subqueries(s)?;
        // the branches of a set operation in turn (a WITH query runs as a
        // statement of its own, its calls with it)
        if !s.unions.is_empty() {
            let mut first = spg_sql::ast::SelectStatement {
                unions: Vec::new(),
                ctes: Vec::new(),
                order_by: Vec::new(),
                limit: None,
                offset: None,
                ..s.clone()
            };
            self.resolve_select_writing_calls(&mut first)?;
            (s.items, s.from, s.where_) = (first.items, first.from, first.where_);
            for (_, branch) in &mut s.unions {
                self.resolve_select_writing_calls(branch)?;
            }
            return Ok(());
        }
        // `lo_get` alone the evaluation answers; next to a call that
        // writes it runs in its turn with the rest of the row's calls
        self.resolve_writing_from_items(s)?;
        if !self.writes_anywhere(s) {
            return Ok(());
        }
        if s.from.is_some() {
            return self.resolve_writing_calls_per_row(s);
        }
        // a call run on its own sees the WITH queries a subquery of the list
        // may read
        let reads_ctes = !s.ctes.is_empty()
            && (s.items.iter())
                .filter_map(|i| match i {
                    SelectItem::Expr { expr, .. } => Some(expr),
                    _ => None,
                })
                .chain(s.where_.as_ref())
                .any(crate::subquery::expr_has_subquery);
        let ctes = if reads_ctes {
            s.ctes.clone()
        } else {
            Vec::new()
        };
        self.resolve_from_less(s, &ctes)
    }

    /// Each call in `e` to a function whose body writes, run now (seeing
    /// `ctes`) and read as its value; whether there was one.
    fn resolve_writing_calls_in(
        &mut self,
        e: &mut Expr,
        ctes: &[spg_sql::ast::Cte],
    ) -> Result<bool, EngineError> {
        let mut failed: Option<EngineError> = None;
        let mut replaced = false;
        crate::expr_analysis::rewrite_nodes_mut(e, &mut |n| {
            if failed.is_none() && self.is_writing_subquery(n) {
                match self.writing_subquery_value(n) {
                    Ok(v) => (*n, replaced) = (v, true),
                    Err(e) => failed = Some(e),
                }
                return true;
            }
            if failed.is_none() && matches!(n, Expr::FieldAccess { .. }) {
                match self.writing_set_field(n) {
                    Ok(Some(e)) => (*n, replaced) = (e, true),
                    Ok(None) => return false,
                    Err(e) => failed = Some(e),
                }
                return true;
            }
            let Expr::FunctionCall { name, .. } = n else {
                return false;
            };
            // only a name a writing body answers to is probed: the probe
            // runs any other call once more
            let cat = self.active_catalog();
            let writing = cat
                .functions_on_path(name)
                .iter()
                .any(|f| writes_in(cat, f) || sql_bodies::as_plpgsql_setof(f).is_some());
            let set = self.returns_a_set(name);
            let large_object = self.is_large_object_call(n);
            if failed.is_some() || !large_object && !writing {
                return false;
            }
            let value = if large_object {
                self.large_object_call_value(n)
            } else if set {
                self.writing_set_call(n)
            } else {
                self.writing_call_value(n, ctes)
            };
            match value {
                Ok(Some(e)) => {
                    *n = e;
                    replaced = true;
                    true
                }
                Ok(None) => false,
                Err(e) => {
                    failed = Some(e);
                    true
                }
            }
        });
        failed.map_or(Ok(replaced), Err)
    }

    /// The call `e` as its value, when evaluating it reaches a body that
    /// writes; `None` for any other call, which evaluation answers itself.
    fn writing_call_value(
        &mut self,
        e: &Expr,
        ctes: &[spg_sql::ast::Cte],
    ) -> Result<Option<Expr>, EngineError> {
        let probe = spg_sql::ast::SelectStatement {
            items: alloc::vec![SelectItem::Expr {
                expr: e.clone(),
                alias: None
            }],
            ctes: ctes.to_vec(),
            ..spg_sql::ast::SelectStatement::default()
        };
        let (def, args) = match self.exec_select_cancel(&probe, CancelToken::none()) {
            Err(EngineError::Eval(EvalError::WritingCall { def, args })) => (def, args),
            _ => return Ok(None),
        };
        let v = self.call_writing_function(&def, args)?;
        let literal = value_expr(v)?;
        if def.returns.trim().eq_ignore_ascii_case("void") {
            return Ok(Some(literal));
        }
        Ok(Some(Expr::Cast {
            expr: alloc::boxed::Box::new(literal),
            target: crate::eval::declared_return_cast_target(def.returns.trim()),
        }))
    }

    /// Run a writing body with the engine writable, as a DO block runs.
    fn call_writing_function(
        &mut self,
        def: &FunctionDef,
        values: Vec<Value<'static>>,
    ) -> Result<Value<'static>, EngineError> {
        let mut bare = def.clone();
        bare.config.clear();
        self.in_routine(def, |e| e.call_writing_body(&bare, values))
    }

    fn call_writing_body(
        &mut self,
        def: &FunctionDef,
        values: Vec<Value<'static>>,
    ) -> Result<Value<'static>, EngineError> {
        let mut block = crate::plpgsql::with_arguments(def, values.clone())?;
        self.with_session_facts(Some(def), &mut block);
        self.ran_writing_call = true;
        let routine = crate::plpgsql::routine_label(def);
        let out = self.run_plpgsql_live(&routine, |h| {
            triggers::call_plpgsql_scalar_live(
                &def.name,
                &block,
                (&[], &values),
                h.dts,
                Some(h.select_into),
                Some(h.for_query),
                None,
                Some(h.notices),
                (Some((h.write, h.savepoint)), Some(h.trace)),
            )
        })?;
        scalar_result(self.active_catalog(), def, out).map_err(EngineError::Eval)
    }
}

/// A scalar plpgsql call's value: a void value, not NULL, for a VOID
/// function (PostgreSQL 18.6's; a SQL function's is NULL), an error for a
/// body that fell out of the bottom, else the declared return type's.
pub(crate) fn scalar_result(
    cat: &spg_storage::Catalog,
    def: &spg_storage::FunctionDef,
    out: Option<Value<'static>>,
) -> Result<Value<'static>, EvalError> {
    let declared = def.returns.trim();
    let Some(v) = out else {
        if declared.eq_ignore_ascii_case("VOID") {
            return Ok(Value::Void);
        }
        return Err(EvalError::InContext {
            inner: alloc::boxed::Box::new(EvalError::Raised {
                sqlstate: "2F005".into(),
                message: "control reached end of function without RETURN".into(),
            }),
            context: alloc::format!("PL/pgSQL function {}", crate::plpgsql::routine_label(def)),
        });
    };
    // a row of OUT parameters is already the result
    if declared.eq_ignore_ascii_case("record") {
        return Ok(v);
    }
    if let Some(row) = crate::plpgsql::as_composite(cat, declared, v.clone()) {
        return row;
    }
    crate::eval::cast::cast_value(
        v.into_owned(),
        spg_sql::ast::CastTarget::Named(alloc::string::String::from(declared)),
    )
    .map_err(|e| crate::plpgsql::errors::casting_return(def, e))
}

/// A value as an expression that reads it back. A literal cannot be void,
/// so a void value is a call that answers one and does nothing else.
fn value_expr(v: Value<'static>) -> Result<Expr, EngineError> {
    if matches!(v, Value::Void) {
        return Ok(void_expr());
    }
    crate::substitute::value_to_literal_expr_permissive(v)
}

fn void_expr() -> Expr {
    Expr::FunctionCall {
        syntax: spg_sql::ast::CallSyntax::Catalog,
        name: alloc::string::String::from("pg_sleep"),
        args: alloc::vec![Expr::Literal(spg_sql::ast::Literal::Integer(0))],
    }
}
