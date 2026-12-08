//! A SQL-standard routine body, `RETURN …` or `BEGIN ATOMIC … END`, binds
//! the user collations it names when the routine is made, as PostgreSQL
//! 18.6 binds them by oid: a call under any search path uses the same
//! collation. A body given as a string resolves them at each call, under
//! the caller's path.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_sql::ast::{CreateFunctionStatement, Expr, FunctionBody, SelectStatement, Statement};

use crate::substitute::{walk_delete_exprs_mut, walk_insert_exprs_mut, walk_update_exprs_mut};
use crate::{Engine, EngineError};

/// The text the parser keeps for a SQL-standard body: its statements as
/// they print, one per line.
fn printed(stmts: &[Statement]) -> String {
    let each: Vec<String> = stmts.iter().map(ToString::to_string).collect();
    each.join(";\n")
}

impl Engine {
    /// The body `s` stores, a SQL-standard one's collations bound.
    pub(super) fn stored_body_text(&self, s: &CreateFunctionStatement) -> String {
        let body = match &s.body {
            FunctionBody::PlPgSql { src, .. } => return src.clone(),
            FunctionBody::Raw(body) => body,
        };
        if !s.language.eq_ignore_ascii_case("sql") || self.sess().speaks_mysql {
            return body.clone();
        }
        // the parser prints a SQL-standard body's statements; a string body
        // is kept as written, and reads back to other text
        let Ok(mut stmts) = spg_sql::parser::parse_stored_statements(body) else {
            return body.clone();
        };
        if printed(&stmts) != *body {
            return body.clone();
        }
        for stmt in &mut stmts {
            self.bind_statement_collations(stmt);
        }
        printed(&stmts)
    }

    fn bind_statement_collations(&self, stmt: &mut Statement) {
        let mut each = |e: &mut Expr| {
            e.for_each_node_mut::<EngineError>(
                &mut |n| {
                    if let Expr::Collate { collation, .. } = n {
                        self.bind_collation_name(collation);
                    }
                    Ok(())
                },
                &mut |q: &mut SelectStatement| {
                    self.bind_collations(q);
                    Ok(())
                },
            )
        };
        let _ = match stmt {
            Statement::Select(q) => {
                self.bind_collations(q);
                Ok(())
            }
            Statement::Insert(i) => {
                if let Some(q) = &mut i.select_source {
                    self.bind_collations(q);
                }
                walk_insert_exprs_mut(i, &mut each)
            }
            Statement::Update(u) => walk_update_exprs_mut(u, &mut each),
            Statement::Delete(d) => walk_delete_exprs_mut(d, &mut each),
            _ => Ok(()),
        };
    }
}
