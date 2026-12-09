//! What follows a table into another schema (`ALTER TABLE … SET SCHEMA`),
//! as on PostgreSQL: the sequences it owns and what names them, its write
//! counters, and the views and SQL-standard routine bodies that name it.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::namespace::{bare_of, qualified_key, schema_of, sibling_key, written_key};

use crate::{Engine, EngineError};

impl Engine {
    /// After the table keyed `old` became `new`.
    pub(super) fn follow_table_move(&mut self, old: &str, new: &str) -> Result<(), EngineError> {
        let owned: Vec<(String, String)> = self
            .active_catalog()
            .sequences_all()
            .iter()
            .filter(|(_, d)| d.owned_by.as_ref().is_some_and(|(t, _)| t == new))
            .map(|(k, _)| (k.clone(), sibling_key(new, bare_of(k))))
            .filter(|(from, to)| from != to)
            .collect();
        for (from, to) in &owned {
            self.rename_sequence(from, to)?;
        }
        self.shared.move_table_stats(old, new);
        self.rewrite_view_bodies_for_rename(old, new);
        Ok(())
    }
    /// A relation rename carried into every stored view body of its
    /// database, which is text here where PostgreSQL holds oids; the body is
    /// re-rendered as `CREATE VIEW` renders it.
    pub(super) fn rewrite_view_bodies_for_rename(&mut self, old: &str, new: &str) {
        use spg_sql::ast::Statement;
        // a body names its relations without the database
        let written = |key: &str| qualified_key(schema_of(key), bare_of(key));
        let (old, new) = (written(old), written(new));
        self.rewrite_view_bodies(|body| {
            let Ok(Statement::Select(mut sel)) = spg_sql::parser::parse_stored_statement(body)
            else {
                return None;
            };
            crate::substitute::rename_relation_in_select(&mut sel, &old, &new)
                .then(|| alloc::format!("{}", Statement::Select(sel)))
        });
        // a SQL-standard routine body binds its relations as a view does
        let (old, new) = (written_key(&old), written_key(&new));
        let table = |t: &mut String| {
            let hit = written_key(t) == old;
            if hit {
                t.clone_from(&new);
            }
            hit
        };
        self.edit_standard_bodies(&super::schema_rename_exprs::Edit::new(&|_| false, &table));
    }

    pub(super) fn rewrite_view_bodies(&mut self, rewrite: impl Fn(&str) -> Option<String>) {
        let cat = self.active_catalog();
        let views = cat
            .views_all()
            .iter()
            .map(|(key, def)| (key, &def.body, false));
        let matviews = cat
            .materialized_views()
            .iter()
            .map(|(key, body)| (key, body, true));
        let rewritten = views
            .chain(matviews)
            .filter(|(key, _, _)| cat.in_current_database(key))
            .filter_map(|(key, body, materialized)| {
                Some((key.clone(), rewrite(body)?, materialized))
            })
            .collect();
        self.store_view_bodies(rewritten);
    }
}
