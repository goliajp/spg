//! A `LANGUAGE sql` function's body, checked when the function is made.
//!
//! PostgreSQL 18.6 parses the body and analyses each statement at CREATE
//! FUNCTION unless `check_function_bodies` is off, which pg_dump sets. SPG
//! stored the text unread: `SELECT nosuchcol FROM t` and `SELEC 1` were
//! accepted and failed at the first call.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    CastTarget, CreateFunctionStatement, Expr, FunctionArgType, FunctionBody, Literal, Statement,
};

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
        if off || !s.language.eq_ignore_ascii_case("sql") {
            return Ok(());
        }
        let FunctionBody::Raw(body) = &s.body else {
            return Ok(());
        };
        let stmts = spg_sql::parser::parse_statements(body).map_err(EngineError::Parse)?;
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
