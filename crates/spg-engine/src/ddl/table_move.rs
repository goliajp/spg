//! What follows a table into another schema (`ALTER TABLE … SET SCHEMA`),
//! as on PostgreSQL: the sequences it owns and what names them, its write
//! counters, and the views that name it.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::namespace::{bare_of, qualified_key, schema_of, sibling_key};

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
        let rewritten = |body: &str| -> Option<String> {
            let Ok(Statement::Select(mut sel)) = spg_sql::parser::parse_statement(body) else {
                return None;
            };
            crate::substitute::rename_relation_in_select(&mut sel, &old, &new)
                .then(|| alloc::format!("{}", Statement::Select(sel)))
        };
        let cat = self.active_catalog();
        let views: Vec<(String, String)> = (cat.views_all().iter())
            .filter(|(key, _)| cat.in_current_database(key))
            .filter_map(|(key, def)| Some((key.clone(), rewritten(&def.body)?)))
            .collect();
        let materialized: Vec<(String, String)> = (cat.materialized_views().iter())
            .filter(|(key, _)| cat.in_current_database(key))
            .filter_map(|(key, body)| Some((key.clone(), rewritten(body)?)))
            .collect();
        let cat = self.active_catalog_mut();
        for (key, body) in views {
            cat.set_view_body(&key, body);
        }
        for (key, body) in materialized {
            cat.set_materialized_view_body(&key, body);
        }
    }
}
