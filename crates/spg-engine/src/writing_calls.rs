//! A PL/pgSQL function whose body writes, called from a SELECT with no
//! FROM: `SELECT add_user('x')`. Expression evaluation holds the engine
//! immutably, so the body cannot write there; such a SELECT has one row,
//! so the call runs once, before the statement, where the engine is
//! writable, and the statement reads its value. PostgreSQL 18.6 runs it.

use alloc::vec::Vec;

use spg_sql::ast::{Expr, PlPgSqlStmt, PlPgSqlStmtKind, SelectItem, Statement};
use spg_storage::{FunctionDef, Value};

use crate::eval::EvalError;
use crate::{CancelToken, Engine, EngineError, triggers};

/// Whether a body writes: an INSERT, UPDATE, DELETE, MERGE or TRUNCATE it
/// runs, or a CALL, whose procedure may.
pub(crate) fn body_writes(block: &spg_sql::ast::PlPgSqlBlock) -> bool {
    block_any(block, &|k| {
        matches!(k, PlPgSqlStmtKind::EmbeddedSql(st) if matches!(
            **st,
            Statement::Insert(_)
                | Statement::Update(_)
                | Statement::Delete(_)
                | Statement::Merge(_)
                | Statement::Truncate { .. }
                | Statement::Call { .. }
        ))
    })
}

/// Whether any statement of `block`, at any depth, is one `f` names.
pub(crate) fn block_any(
    block: &spg_sql::ast::PlPgSqlBlock,
    f: &dyn Fn(&PlPgSqlStmtKind) -> bool,
) -> bool {
    fn any(stmts: &[PlPgSqlStmt], f: &dyn Fn(&PlPgSqlStmtKind) -> bool) -> bool {
        stmts.iter().any(|s| {
            f(&s.kind)
                || match &s.kind {
                    PlPgSqlStmtKind::Block(b) => block_any(b, f),
                    PlPgSqlStmtKind::If {
                        branches,
                        else_branch,
                    } => branches.iter().any(|(_, b)| any(b, f)) || any(else_branch, f),
                    PlPgSqlStmtKind::Case {
                        branches,
                        else_branch,
                        ..
                    } => {
                        branches.iter().any(|(_, b)| any(b, f))
                            || else_branch.as_deref().is_some_and(|b| any(b, f))
                    }
                    PlPgSqlStmtKind::While { body, .. }
                    | PlPgSqlStmtKind::ForRange { body, .. }
                    | PlPgSqlStmtKind::Loop { body, .. }
                    | PlPgSqlStmtKind::ForEach { body, .. }
                    | PlPgSqlStmtKind::ForQuery { body, .. }
                    | PlPgSqlStmtKind::ForExecute { body, .. } => any(body, f),
                    _ => false,
                }
        })
    }
    any(&block.statements, f) || block.exception_handlers.iter().any(|h| any(&h.body, f))
}

/// A function that moves a sequence, or a PL/pgSQL one that writes: only a statement
/// that can write those back may run it.
fn changes_state(f: &FunctionDef) -> bool {
    crate::stmt_sequences::names_sequences(&f.body)
        || f.language.eq_ignore_ascii_case("plpgsql")
            && spg_sql::parse_function_body(f.body.trim()).is_ok_and(|b| body_writes(&b))
}

impl Engine {
    /// Whether `s` calls a function [`changes_state`] says may change it,
    /// where nothing could write the change back: a read streams its rows
    /// before it evaluates them, too late to go elsewhere.
    pub(crate) fn read_calls_changing_function(&self, s: &spg_sql::ast::SelectStatement) -> bool {
        let cat = self.active_catalog();
        if cat.functions().is_empty() || crate::stmt_sequences::open() {
            return false;
        }
        let Ok(tokens) = spg_sql::lexer::tokenize(&alloc::string::ToString::to_string(s)) else {
            return false;
        };
        tokens.windows(2).any(|w| match w {
            [
                spg_sql::lexer::Token::Ident(f),
                spg_sql::lexer::Token::LParen,
            ] => cat.functions_on_path(f).iter().any(|d| changes_state(d)),
            _ => false,
        })
    }

    /// Each call in a no-FROM SELECT's list to a function whose body
    /// writes, run now and read as its value.
    pub(crate) fn pre_resolve_writing_calls(
        &mut self,
        stmt: &mut Statement,
    ) -> Result<(), EngineError> {
        let Statement::Select(s) = stmt else {
            return Ok(());
        };
        if s.from.is_some() || !s.unions.is_empty() || !s.ctes.is_empty() {
            return Ok(());
        }
        for item in &mut s.items {
            let SelectItem::Expr { expr, alias } = item else {
                continue;
            };
            let named = spg_sql::ast::figure_column_name(expr);
            if self.resolve_writing_calls_in(expr)? && alias.is_none() {
                *alias = named;
            }
        }
        Ok(())
    }

    /// An INSERT's VALUES cells that call a user function, as their values:
    /// the cells are read later with no engine at hand, where a body of more
    /// than one statement cannot run.
    pub(crate) fn pre_resolve_values_calls(
        &mut self,
        rows: &mut [Vec<Expr>],
    ) -> Result<(), EngineError> {
        if self.active_catalog().functions().is_empty() {
            return Ok(());
        }
        for cell in rows.iter_mut().flatten() {
            let mut calls = false;
            let mut probe = cell.clone();
            crate::expr_analysis::rewrite_nodes_mut(&mut probe, &mut |n| {
                let user = |name: &str| !self.active_catalog().functions_on_path(name).is_empty();
                calls |= matches!(n, Expr::FunctionCall { name, .. } if user(name));
                false
            });
            if !calls {
                continue;
            }
            self.resolve_writing_calls_in(cell)?;
            let probe = spg_sql::ast::SelectStatement {
                items: alloc::vec![SelectItem::Expr {
                    expr: cell.clone(),
                    alias: None
                }],
                ..spg_sql::ast::SelectStatement::default()
            };
            if let crate::QueryResult::Rows { rows, .. } =
                self.exec_select_cancel(&probe, CancelToken::none())?
            {
                let v = rows
                    .into_iter()
                    .next()
                    .and_then(|r| r.values.into_iter().next());
                *cell = value_expr(v.unwrap_or(Value::Null))?;
            }
        }
        Ok(())
    }

    /// Each call in `e` to a function whose body writes, run now and read
    /// as its value; whether there was one.
    fn resolve_writing_calls_in(&mut self, e: &mut Expr) -> Result<bool, EngineError> {
        let mut failed: Option<EngineError> = None;
        let mut replaced = false;
        crate::expr_analysis::rewrite_nodes_mut(e, &mut |n| {
            let Expr::FunctionCall { name, .. } = n else {
                return false;
            };
            // only a name a writing body answers to is probed: the probe
            // runs any other call once more
            let writes = |f: &&FunctionDef| {
                f.language.eq_ignore_ascii_case("plpgsql")
                    && spg_sql::parse_function_body(f.body.trim()).is_ok_and(|b| body_writes(&b))
            };
            let fns = self.active_catalog().functions_on_path(name);
            if failed.is_some() || !fns.iter().any(writes) {
                return false;
            }
            match self.writing_call_value(n) {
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
    fn writing_call_value(&mut self, e: &Expr) -> Result<Option<Expr>, EngineError> {
        let probe = spg_sql::ast::SelectStatement {
            items: alloc::vec![SelectItem::Expr {
                expr: e.clone(),
                alias: None
            }],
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
        let mut block = crate::plpgsql::with_arguments(def, values.clone())?;
        crate::plpgsql::with_composite_types(self.active_catalog(), &mut block);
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
        // PG: a non-void function that falls out of the bottom.
        return Err(EvalError::TypeMismatch {
            detail: alloc::format!(
                "control reached end of function {:?} without RETURN",
                def.name
            ),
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
    .or_else(|_| Ok(Value::Null))
}

/// A value as an expression that reads it back. A literal cannot be void,
/// so a void value is a call that answers one and does nothing else.
fn value_expr(v: Value<'static>) -> Result<Expr, EngineError> {
    if matches!(v, Value::Void) {
        return Ok(Expr::FunctionCall {
            syntax: spg_sql::ast::CallSyntax::Catalog,
            name: alloc::string::String::from("pg_sleep"),
            args: alloc::vec![Expr::Literal(spg_sql::ast::Literal::Integer(0))],
        });
    }
    crate::substitute::value_to_literal_expr_permissive(v)
}
