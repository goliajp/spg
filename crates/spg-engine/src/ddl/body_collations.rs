//! A SQL-standard routine body, `RETURN …` or `BEGIN ATOMIC … END`, binds
//! the relations and user collations it names when the routine is made, as
//! PostgreSQL 18.6 binds them by oid: a call under any search path reads the
//! same objects, and a rename is followed. A body given as a string
//! resolves them at each call, under the caller's path.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_sql::ast::{BodyForm, CreateFunctionStatement, FunctionBody, Statement};

use spg_sql::namespace::{bare_of, is_qualified, schema_of, written_key};

use super::schema_rename_exprs::{Edit, edit_statement, expr_edited, statement_edited};
use crate::Engine;
use crate::qualify::stored_relation_key;

/// The text the parser keeps for a SQL-standard body: its statements as
/// they print, one per line.
fn printed(stmts: &[Statement]) -> String {
    let each: Vec<String> = stmts.iter().map(ToString::to_string).collect();
    each.join(";\n")
}

/// `body`, a routine's whose body was written as `form`, edited when it is
/// a SQL-standard one; `None` for a string body or when the edit changes
/// nothing. A body an older image holds is standard when it reads back as
/// the parser prints it.
fn standard_edited(body: &str, form: Option<BodyForm>, ed: &Edit<'_>) -> Option<String> {
    if form.is_some_and(|f| !f.is_standard()) {
        return None;
    }
    let stmts = spg_sql::parser::parse_stored_statements(body).ok()?;
    if form.is_none() && printed(&stmts) != body {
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
    /// The body `s` stores: a SQL-standard one with the relations and user
    /// collations it names bound, as PostgreSQL 18.6 binds them by oid.
    pub(super) fn stored_body_text(&self, s: &CreateFunctionStatement) -> String {
        let body = match &s.body {
            FunctionBody::PlPgSql { src, .. } => return src.clone(),
            FunctionBody::Raw(body) => body,
        };
        let sql = s.language.eq_ignore_ascii_case("sql");
        if !sql || !s.body_form.is_standard() || self.sess().speaks_mysql {
            return body.clone();
        }
        let Ok(mut stmts) = spg_sql::parser::parse_stored_statements(body) else {
            return body.clone();
        };
        for stmt in &mut stmts {
            self.bind_statement_names(stmt);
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
            .filter_map(|(k, f)| Some((k.clone(), standard_edited(&f.body, f.body_form, ed)?)))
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

    /// Bind each relation, user function and user collation `stmt` names,
    /// each name once.
    fn bind_statement_names(&self, stmt: &mut Statement) {
        let cat = self.active_catalog();
        // a relation in `public` is keyed by its bare name, and stays bare
        let table = |t: &mut String| {
            let key = (!is_qualified(t)).then(|| stored_relation_key(cat, t, false));
            if let Some(Some(key)) = key.filter(|k| k.as_deref().is_some_and(is_qualified)) {
                *t = key;
            }
            false
        };
        let bind = |c: &mut String| {
            self.bind_collation_name(c);
            false
        };
        let node = |n: &mut spg_sql::ast::Expr| {
            super::view_routines::bind_node(n, cat);
            false
        };
        let ed = Edit::new(&node, &table).with_collation(&bind);
        edit_statement(stmt, &ed);
    }
}
