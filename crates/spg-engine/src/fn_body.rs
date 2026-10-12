//! A `LANGUAGE sql` function's body, checked when the function is made.
//!
//! PostgreSQL 18.6 parses the body and analyses each statement at CREATE
//! FUNCTION unless `check_function_bodies` is off, which pg_dump sets. A
//! PL/pgSQL body is checked there too: its RETURNs and its variables.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    CastTarget, CreateFunctionStatement, Expr, FunctionArgMode, FunctionArgType, FunctionBody,
    FunctionReturn, Literal, Statement,
};
use spg_sql::lexer::Token;

use crate::{Engine, EngineError};

impl Engine {
    pub(crate) fn check_function_body(
        &self,
        s: &CreateFunctionStatement,
    ) -> Result<(), EngineError> {
        let off = self
            .sess()
            .session_params
            .get("check_function_bodies")
            .is_some_and(|v| {
                matches!(
                    v.to_ascii_lowercase().as_str(),
                    "off" | "false" | "0" | "no"
                )
            });
        // a VOID function's RETURN carries nothing, nor one with OUT
        // parameters, whose values are the result
        let outs = s
            .args
            .iter()
            .any(|a| matches!(a.mode, FunctionArgMode::Out | FunctionArgMode::InOut));
        if let (false, FunctionBody::PlPgSql { src, .. }) = (off, &s.body)
            && (outs || matches!(s.returns, FunctionReturn::Void))
            && returns_a_value(src)
        {
            let to = if outs {
                "with OUT parameters"
            } else {
                "returning void"
            };
            return Err(EngineError::Unsupported(alloc::format!(
                "RETURN cannot have a parameter in function {to}"
            )));
        }
        // a variable a PL/pgSQL body assigns to must be one it declares
        if let (false, FunctionBody::PlPgSql { block, src }) = (off, &s.body) {
            let params: Vec<String> = s.args.iter().filter_map(|a| a.name.clone()).collect();
            spg_sql::plpgsql_scope::check_body(block, src, &params).map_err(EngineError::Parse)?;
        }
        // a PL/pgSQL body that does not parse is refused here, as PG does
        if let (false, FunctionBody::Raw(body)) = (off, &s.body)
            && s.language.eq_ignore_ascii_case("plpgsql")
        {
            spg_sql::parse_function_body(body).map_err(EngineError::Parse)?;
        }
        if off || !s.language.eq_ignore_ascii_case("sql") {
            return Ok(());
        }
        let FunctionBody::Raw(body) = &s.body else {
            return Ok(());
        };
        let stmts = spg_sql::parser::parse_statements(body).map_err(EngineError::Parse)?;
        // OUT parameters are the row its last statement answers
        let answers = |st: &Statement| match st {
            Statement::Select(_) => true,
            Statement::Insert(i) => i.returning.is_some(),
            Statement::Update(u) => u.returning.is_some(),
            Statement::Delete(d) => d.returning.is_some(),
            Statement::Merge(m) => m.returning.is_some(),
            _ => false,
        };
        if outs && !stmts.last().is_some_and(answers) {
            return Err(EngineError::Raised {
                sqlstate: alloc::borrow::Cow::Borrowed("42P13"),
                message: String::from(
                    "return type mismatch in function declared to return record\nDETAIL:  \
                     Function's final statement must be SELECT or INSERT/UPDATE/DELETE/MERGE RETURNING.",
                ),
            });
        }
        // Each argument as a typed NULL: its name (unless a column of the
        // statement's tables has it, which wins, as in PostgreSQL) and `$n`.
        let args: Vec<(Option<String>, Expr)> = s
            .args
            .iter()
            .map(|a| {
                let ty = match &a.ty {
                    FunctionArgType::Typed(t) => alloc::format!("{t}"),
                    FunctionArgType::Raw(r) => r.clone(),
                };
                let null = Expr::Cast {
                    expr: alloc::boxed::Box::new(Expr::Literal(Literal::Null)),
                    target: CastTarget::Named(ty),
                };
                (a.name.clone(), null)
            })
            .collect();
        for mut stmt in stmts {
            let scope = self.statement_columns(&stmt);
            let mut bind = |e: &mut Expr| bind_args(e, &args, &scope);
            let walked = match &mut stmt {
                Statement::Select(q) => crate::substitute::walk_select_exprs_mut(q, &mut bind),
                Statement::Insert(i) => crate::substitute::walk_insert_exprs_mut(i, &mut bind),
                Statement::Update(u) => crate::substitute::walk_update_exprs_mut(u, &mut bind),
                Statement::Delete(d) => crate::substitute::walk_delete_exprs_mut(d, &mut bind),
                // DDL and the rest are not analysed before they run.
                _ => continue,
            };
            walked?;
            self.describe_prepared_checked(&stmt)?;
        }
        Ok(())
    }

    /// The column names the statement's own tables bring.
    fn statement_columns(&self, stmt: &Statement) -> Vec<String> {
        let cat = self.active_catalog();
        let table = |name: &str| {
            cat.get(name)
                .map(|t| {
                    t.schema()
                        .columns
                        .iter()
                        .map(|c| c.name.clone())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        };
        match stmt {
            Statement::Select(q) => crate::select::from_columns(cat, q)
                .iter()
                .map(|c| c.name.clone())
                .collect(),
            Statement::Insert(i) => table(&i.table),
            Statement::Update(u) => table(&u.table),
            Statement::Delete(d) => table(&d.table),
            _ => Vec::new(),
        }
    }
}

fn bind_args(
    e: &mut Expr,
    args: &[(Option<String>, Expr)],
    scope: &[String],
) -> Result<(), EngineError> {
    e.for_each_node_mut(
        &mut |n| {
            let with = match n {
                Expr::Placeholder(k) => args.get(usize::from(*k).wrapping_sub(1)).map(|(_, v)| v),
                Expr::Column(c)
                    if c.qualifier.is_none()
                        && !scope.iter().any(|s| s.eq_ignore_ascii_case(&c.name)) =>
                {
                    args.iter()
                        .find(|(name, _)| {
                            name.as_deref()
                                .is_some_and(|a| a.eq_ignore_ascii_case(&c.name))
                        })
                        .map(|(_, v)| v)
                }
                _ => None,
            };
            if let Some(v) = with {
                *n = v.clone();
            }
            Ok(())
        },
        &mut |sub| {
            crate::substitute::walk_select_exprs_mut(sub, &mut |inner| {
                bind_args(inner, args, scope)
            })
        },
    )
}

/// Whether a PL/pgSQL body's text has a `RETURN` with a value: `RETURN
/// NULL` and `RETURN;` parse alike, and only the text tells them apart.
fn returns_a_value(src: &str) -> bool {
    let word = |t: &Token, w: &str| matches!(t, Token::Ident(s) if s.eq_ignore_ascii_case(w));
    spg_sql::lexer::tokenize(src).is_ok_and(|tokens| {
        tokens.windows(2).any(|p| {
            word(&p[0], "return")
                && p[1] != Token::Semicolon
                && !word(&p[1], "next")
                && !word(&p[1], "query")
        })
    })
}
