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

mod index;
mod readers;
pub(crate) use index::BodyIndex;
pub(crate) use readers::routine_shown;
pub(super) mod scope;

/// The text the parser keeps for a SQL-standard body: its statements as
/// they print, one per line.
fn printed(stmts: &[Statement]) -> String {
    let each: Vec<String> = stmts.iter().map(ToString::to_string).collect();
    each.join(";\n")
}

/// `body`, a routine's whose body was written as `form`, edited when it is
/// a SQL-standard one; `None` for a string body or when the edit changes
/// nothing. A body an older image holds, of no known form, is edited only
/// when `guess`, and is then standard when it reads back as the parser
/// prints it.
fn standard_edited(
    body: &str,
    form: Option<BodyForm>,
    guess: bool,
    edit: &dyn Fn(&mut Statement) -> bool,
) -> Option<String> {
    if form.map_or(!guess, |f| !f.is_standard()) {
        return None;
    }
    let mut stmts = spg_sql::parser::parse_stored_statements(body).ok()?;
    if form.is_none() && printed(&stmts) != body {
        return None;
    }
    let mut changed = false;
    for stmt in &mut stmts {
        changed |= edit(stmt);
    }
    changed.then(|| printed(&stmts))
}

/// `stmt` edited through `ed`, as its printed text reads back.
fn edited_through(stmt: &mut Statement, ed: &Edit<'_>) -> bool {
    let Some(text) = statement_edited(&stmt.to_string(), ed) else {
        return false;
    };
    match spg_sql::parser::parse_stored_statement(&text) {
        Ok(edited) => {
            *stmt = edited;
            true
        }
        Err(_) => false,
    }
}

/// The named parameters of `s` a body reads as columns, by the types
/// they were declared with.
fn param_columns(s: &CreateFunctionStatement) -> Vec<spg_storage::ColumnSchema> {
    (s.args.iter())
        .filter_map(|a| match (&a.name, &a.ty) {
            (Some(n), spg_sql::ast::FunctionArgType::Typed(t)) => {
                let ty = crate::conversions::column_type_to_data_type(*t);
                Some(spg_storage::ColumnSchema::new(n.clone(), ty, true))
            }
            _ => None,
        })
        .collect()
}

impl Engine {
    /// The body `s` stores: a SQL-standard one with the relations and user
    /// collations it names bound, as PostgreSQL 18.6 binds them by oid.
    pub(super) fn stored_body_text(&self, s: &CreateFunctionStatement) -> String {
        let body = match &s.body {
            FunctionBody::PlPgSql { src, .. } => return src.clone(),
            FunctionBody::Raw(body) => body,
        };
        // an older release kept every body as written, of no known form
        let sql = s.language.eq_ignore_ascii_case("sql") && !crate::replay_mode::older_release();
        if !sql || !s.body_form.is_standard() || self.sess().speaks_mysql {
            return body.clone();
        }
        // the parse of CREATE wrote it: a type name the path shadows is
        // already qualified, and a bare one is the built-in
        let Ok(mut stmts) = spg_sql::parser::parse_stored_statements(body) else {
            return body.clone();
        };
        let params = param_columns(s);
        for stmt in &mut stmts {
            if let Statement::Select(sel) = stmt {
                let cat = self.active_catalog();
                crate::default_text::user_call_args::bind_shadowing(sel, &params, cat);
            }
            self.bind_statement_names(stmt);
        }
        printed(&stmts)
    }

    /// Each SQL-standard body edited through `ed`: PostgreSQL 18.6 keeps
    /// such a body's names as oids, so they follow a rename. A string body
    /// is left as written.
    pub(super) fn edit_standard_bodies(&mut self, ed: &Edit<'_>) {
        self.edit_bodies(true, &|stmt| edited_through(stmt, ed));
    }

    /// [`Self::edit_standard_bodies`] for a rename an older release did not
    /// carry into a routine body: a body it made is left as it was.
    pub(super) fn edit_declared_standard_bodies(&mut self, ed: &Edit<'_>) {
        self.edit_bodies(false, &|stmt| edited_through(stmt, ed));
    }

    /// The relation written `old` now `new` in each SQL-standard body,
    /// with the column qualifiers naming it; not where a WITH query or an
    /// alias takes the name, nor in a body an older release made.
    pub(super) fn rename_relation_in_bodies(&mut self, old: &str, new: &str) {
        self.edit_bodies(false, &|stmt| scope::rename_relation(stmt, old, new));
    }

    fn edit_bodies(&mut self, guess: bool, edit: &dyn Fn(&mut Statement) -> bool) {
        let cat = self.active_catalog();
        let edited: Vec<(String, String)> = (cat.functions().iter())
            .filter(|(k, f)| cat.in_current_database(k) && f.language.eq_ignore_ascii_case("sql"))
            .filter_map(|(k, f)| {
                Some((
                    k.clone(),
                    standard_edited(&f.body, f.body_form, guess, edit)?,
                ))
            })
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
        // written with its schema, `public` and a temporary one too, so a
        // later search path does not reach another relation of the name
        let table = |t: &mut String| {
            let key = (!is_qualified(t)).then(|| stored_relation_key(cat, t, false));
            if let Some(Some(key)) = key {
                *t = written_key(&key);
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
        let ed = (Edit::new(&node, &table).with_collation(&bind)).with_written_public();
        // a WITH query of a relation's name is no relation
        scope::mask_ctes(stmt);
        edit_statement(stmt, &ed);
        scope::unmask_ctes(stmt);
    }
}
