//! A `LANGUAGE sql` function's body, checked when the function is made.
//!
//! PostgreSQL 18.6 parses the body and analyses each statement at CREATE
//! FUNCTION unless `check_function_bodies` is off, which pg_dump sets. A
//! PL/pgSQL body is checked there too: its RETURNs and its variables.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    CastTarget, CreateFunctionStatement, Expr, FunctionArgType, FunctionBody, FunctionReturn,
    Literal, Statement,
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
        // a VOID function's RETURN carries nothing, as its parse says
        if let (false, FunctionReturn::Void, FunctionBody::PlPgSql { src, .. }) =
            (off, &s.returns, &s.body)
            && returns_a_value(src)
        {
            return Err(EngineError::Unsupported(String::from(
                "RETURN cannot have a parameter in function returning void",
            )));
        }
        // a variable a PL/pgSQL body assigns to must be one it declares
        if let (false, FunctionBody::PlPgSql { block, src }) = (off, &s.body) {
            let params: Vec<String> = s.args.iter().filter_map(|a| a.name.clone()).collect();
            unknown_variable(block, src, &params)?;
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

/// The first assignment (`x := …`, `SELECT … INTO x`, `FOREACH x`) to a
/// name no scope around it declares, as PostgreSQL 18.6 refuses it,
/// pointing at that assignment of it.
fn unknown_variable(
    block: &spg_sql::ast::PlPgSqlBlock,
    src: &str,
    params: &[String],
) -> Result<(), EngineError> {
    use spg_sql::ast::{AssignTarget, PlPgSqlStmt, PlPgSqlStmtKind as K};
    fn walk(
        stmts: &[PlPgSqlStmt],
        scope: &mut Vec<String>,
        seen: &mut Vec<(String, bool)>,
    ) -> Option<(String, usize, bool)> {
        for st in stmts {
            // each name the statement assigns, and whether FOREACH names it
            let mut targets: Vec<(String, bool)> = Vec::new();
            match &st.kind {
                K::Assign {
                    target: AssignTarget::Local(n),
                    ..
                } => targets.push((n.clone(), false)),
                K::SelectInto { var, .. } => {
                    targets.extend(var.split(',').map(|v| (v.into(), false)))
                }
                K::ForEach { var, .. } => targets.push((var.clone(), true)),
                _ => {}
            }
            for (t, foreach) in targets {
                let name = t
                    .trim()
                    .split('.')
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                seen.push((name.clone(), foreach));
                let known = name.starts_with('$') || scope.iter().any(|v| *v == name);
                if !known {
                    let nth = seen
                        .iter()
                        .filter(|n| n.0 == name && n.1 == foreach)
                        .count();
                    return Some((name, nth, foreach));
                }
            }
            let mark = scope.len();
            let found = match &st.kind {
                K::Block(b) => block_scope(b, scope, seen),
                K::If {
                    branches,
                    else_branch,
                } => branches
                    .iter()
                    .find_map(|(_, b)| walk(b, scope, seen))
                    .or_else(|| walk(else_branch, scope, seen)),
                K::Case {
                    branches,
                    else_branch,
                    ..
                } => branches
                    .iter()
                    .find_map(|(_, b)| walk(b, scope, seen))
                    .or_else(|| walk(else_branch.as_deref()?, scope, seen)),
                K::While { body, .. } | K::Loop { body, .. } | K::ForEach { body, .. } => {
                    walk(body, scope, seen)
                }
                K::ForRange { var, body, .. }
                | K::ForQuery { var, body, .. }
                | K::ForExecute { var, body, .. } => {
                    scope.push(var.to_ascii_lowercase());
                    walk(body, scope, seen)
                }
                _ => None,
            };
            scope.truncate(mark);
            if found.is_some() {
                return found;
            }
        }
        None
    }
    fn block_scope(
        b: &spg_sql::ast::PlPgSqlBlock,
        scope: &mut Vec<String>,
        seen: &mut Vec<(String, bool)>,
    ) -> Option<(String, usize, bool)> {
        // the caller takes them back when the block's statement ends
        scope.extend(b.declarations.iter().map(|d| d.name.to_ascii_lowercase()));
        walk(&b.statements, scope, seen).or_else(|| {
            b.exception_handlers
                .iter()
                .find_map(|h| walk(&h.body, scope, seen))
        })
    }
    let mut scope: Vec<String> = params.iter().map(|p| p.to_ascii_lowercase()).collect();
    scope.push(String::from("found"));
    let Some((name, nth, foreach)) = block_scope(block, &mut scope, &mut Vec::new()) else {
        return Ok(());
    };
    // the nth time the body's text assigns to that name
    let at = spg_sql::lexer::tokenize_with_offsets(src, spg_sql::lexer::Dialect::PG)
        .ok()
        .and_then(|(t, o)| {
            let named =
                |k: usize| matches!(&t[k], Token::Ident(w) if w.eq_ignore_ascii_case(&name));
            let after_foreach = |k: usize| {
                k > 0 && matches!(&t[k - 1], Token::Ident(w) if w.eq_ignore_ascii_case("foreach"))
            };
            let assigned = |k: usize| {
                if foreach {
                    return after_foreach(k);
                }
                matches!(t.get(k + 1), Some(Token::ColonEq | Token::Dot))
                    || k > 0 && matches!(&t[k - 1], Token::Into)
            };
            (0..t.len())
                .filter(|&k| named(k) && assigned(k))
                .nth(nth - 1)
                .map(|k| o[k])
        });
    Err(EngineError::Parse(spg_sql::parser::ParseError {
        message: if foreach {
            "loop variable of FOREACH must be a known variable or list of variables".into()
        } else {
            alloc::format!("\"{name}\" is not a known variable")
        },
        token_pos: 0,
        body_pos: at.and_then(|b| u32::try_from(b).ok()),
    }))
}
