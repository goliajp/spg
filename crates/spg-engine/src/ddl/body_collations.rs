//! A SQL-standard routine body, `RETURN …` or `BEGIN ATOMIC … END`, binds
//! the user collations it names when the routine is made, as PostgreSQL
//! 18.6 binds them by oid: a call under any search path uses the same
//! collation. A body given as a string resolves them at each call, under
//! the caller's path.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_sql::ast::{
    CreateFunctionStatement, Expr, FromSlot, FunctionBody, SelectStatement, Statement, TableRef,
};

use spg_sql::namespace::{bare_of, is_qualified, schema_of, written_key};

use super::schema_rename_exprs::{Edit, each_dml_part, expr_edited, statement_edited};
use crate::substitute::{walk_delete_exprs_mut, walk_insert_exprs_mut, walk_update_exprs_mut};
use crate::{Engine, EngineError};

/// The text the parser keeps for a SQL-standard body: its statements as
/// they print, one per line.
fn printed(stmts: &[Statement]) -> String {
    let each: Vec<String> = stmts.iter().map(ToString::to_string).collect();
    each.join(";\n")
}

/// `body`, when it is a SQL-standard one, edited; `None` when it is a
/// string body or the edit changes nothing.
fn standard_edited(body: &str, ed: &Edit<'_>) -> Option<String> {
    let stmts = spg_sql::parser::parse_stored_statements(body).ok()?;
    if printed(&stmts) != body {
        return None;
    }
    let mut changed = false;
    let each: Vec<String> = (stmts.iter().map(ToString::to_string))
        .map(|text| match statement_edited(&text, ed) {
            Some(edited) => {
                changed = true;
                edited
            }
            None => text,
        })
        .collect();
    changed.then(|| each.join(";\n"))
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

    /// Each SQL-standard body edited through `ed`: PostgreSQL 18.6 keeps
    /// such a body's names as oids, so they follow a rename. A string body
    /// is left as written.
    pub(super) fn edit_standard_bodies(&mut self, ed: &Edit<'_>) {
        let cat = self.active_catalog();
        let edited: Vec<(String, String)> = (cat.functions().iter())
            .filter(|(k, f)| cat.in_current_database(k) && f.language.eq_ignore_ascii_case("sql"))
            .filter_map(|(k, f)| Some((k.clone(), standard_edited(&f.body, ed)?)))
            .collect();
        for (key, body) in edited {
            if let Some(f) = self.active_catalog_mut().function_mut(&key) {
                f.body = body;
            }
        }
    }

    /// A user collation now under `new`, once `old`: what names it by its
    /// schema follows it, as PostgreSQL 18.6's views and SQL-standard
    /// bodies follow its oid.
    pub(super) fn follow_collation(&mut self, old: &str, new: &str) {
        let coll = |c: &mut String| {
            let hit =
                is_qualified(c) && schema_of(c) == schema_of(old) && bare_of(c) == bare_of(old);
            if hit {
                *c = written_key(new);
            }
            hit
        };
        let ed = Edit::new(&|_| false, &|_| false).with_collation(&coll);
        let expr = |text: &str, _: &[spg_storage::ColumnSchema]| expr_edited(text, &ed);
        self.edit_stored_texts(&expr, &|text| statement_edited(text, &ed));
        self.rewrite_view_bodies(|body| statement_edited(body, &ed));
        self.edit_standard_bodies(&ed);
    }

    /// Bind each user collation `e` and its subqueries name.
    fn bind_expr_collations(&self, e: &mut Expr) -> Result<(), EngineError> {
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
    }

    fn bind_statement_collations(&self, stmt: &mut Statement) {
        let mut each = |e: &mut Expr| self.bind_expr_collations(e);
        let mut select = |q: &mut SelectStatement| self.bind_collations(q);
        let mut table = |t: &mut TableRef| {
            let _ = t.try_for_each_slot_mut::<EngineError>(&mut |slot| match slot {
                FromSlot::Select(q) => {
                    self.bind_collations(q);
                    Ok(())
                }
                FromSlot::Expr(e) => self.bind_expr_collations(e),
            });
        };
        let mut on = |e: &mut Expr| {
            let _ = self.bind_expr_collations(e);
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
                each_dml_part(&mut i.ctes, None, &mut select, &mut table, &mut on);
                walk_insert_exprs_mut(i, &mut each)
            }
            Statement::Update(u) => {
                let from = u.from_sources.as_deref_mut();
                each_dml_part(&mut u.ctes, from, &mut select, &mut table, &mut on);
                walk_update_exprs_mut(u, &mut each)
            }
            Statement::Delete(d) => {
                let from = d.using.as_deref_mut();
                each_dml_part(&mut d.ctes, from, &mut select, &mut table, &mut on);
                walk_delete_exprs_mut(d, &mut each)
            }
            _ => Ok(()),
        };
    }
}
