//! What depends on a collation: the columns that declare it, and the
//! views reading those.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::namespace::display_key;
use spg_storage::OidClass;

use super::collations::refused;
use crate::{Engine, EngineError};

impl Engine {
    /// Refuse to drop a collation a column declares, or with CASCADE drop
    /// those columns.
    pub(super) fn drop_collation_dependents(
        &mut self,
        key: &str,
        cascade: bool,
    ) -> Result<(), EngineError> {
        let columns = self.collation_columns(key);
        let indexes = self.collation_indexes(key);
        if columns.is_empty() && indexes.is_empty() {
            return Ok(());
        }
        let shown = self.collation_shown(key);
        let (mut detail, mut listed) =
            self.column_dependents(&columns, &format!("collation {shown}"));
        let cat = self.active_catalog();
        for (table, index) in &indexes {
            // qualified only where its bare name does not reach it
            let oid = (cat.oid_of(OidClass::Table, table))
                .and_then(|t| cat.oid_of(OidClass::Index, &format!("{t}/{index}")))
                .expect("every index is given an OID by the statement that makes it");
            let index = crate::system_catalog::relation_display_for_oid(cat, i64::from(oid))
                .expect("an index OID names a relation");
            detail.push(format!("index {index} depends on collation {shown}"));
            listed.push(("index", index));
        }
        if !cascade {
            return Err(refused(format!(
                "cannot drop collation {shown} because other objects depend on it\nDETAIL:  \
                 {}\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
                detail.join("\n")
            )));
        }
        self.notice_cascade(&listed);
        for (table, index) in indexes {
            self.active_catalog_mut()
                .drop_named_index_on(&table, &index);
        }
        self.sync_index_oids();
        self.drop_columns(columns)
    }

    /// The indexes a key of which names the collation `key` in its own
    /// `COLLATE`, as `(table, index)`.
    fn collation_indexes(&self, key: &str) -> Vec<(String, String)> {
        let Some(oid) = self.collation_oid(key) else {
            return Vec::new();
        };
        let names_it = |c: &Option<String>| {
            c.as_deref().and_then(crate::collate_identity::made_oid) == Some(oid)
        };
        let mut found = Vec::new();
        for t in self.active_catalog().iter_tables() {
            for idx in t.indices() {
                if names_it(&idx.collation) || idx.extra_collations.iter().any(names_it) {
                    found.push((t.schema().name.clone(), idx.name.clone()));
                }
            }
        }
        found
    }

    /// For each `(table, column)` depending on `on`, and each view reading
    /// that column: the DETAIL lines a refusal gives, and what a CASCADE
    /// takes.
    pub(crate) fn column_dependents(
        &self,
        columns: &[(String, String)],
        on: &str,
    ) -> (Vec<String>, Vec<(&'static str, String)>) {
        let (mut detail, mut listed) = (Vec::new(), Vec::new());
        for (table, column) in columns {
            let col = format!("{column} of table {}", display_key(table));
            detail.push(format!("column {col} depends on {on}"));
            listed.push(("column", col.clone()));
            for (kind, view) in self.views_reading(table, column) {
                let view = display_key(&view);
                detail.push(format!("{kind} {view} depends on column {col}"));
                listed.push((kind, view));
            }
        }
        (detail, listed)
    }

    /// The columns that declare the collation `key`, as `(table, column)`.
    pub(crate) fn collation_columns(&self, key: &str) -> Vec<(String, String)> {
        let Some(oid) = self.collation_oid(key) else {
            return Vec::new();
        };
        self.active_catalog()
            .iter_tables()
            .flat_map(|t| {
                let s = t.schema();
                s.columns
                    .iter()
                    .filter(|c| c.collation_oid == Some(oid))
                    .map(|c| (s.name.clone(), c.name.clone()))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    pub(crate) fn drop_columns(
        &mut self,
        columns: Vec<(String, String)>,
    ) -> Result<(), EngineError> {
        for (table, column) in columns {
            self.drop_views_reading(&table, &column, false)?;
            self.exec_alter_table(spg_sql::ast::AlterTableStatement {
                name: table,
                if_exists: false,
                only: false,
                view: false,
                targets: alloc::vec![spg_sql::ast::AlterTableTarget::DropColumn {
                    column,
                    if_exists: false,
                    cascade: true,
                }],
            })?;
        }
        Ok(())
    }

    /// The collations in `schema`, marked for `DROP SCHEMA`'s listing.
    pub(crate) fn collations_in_schema(&self, schema: &str) -> Vec<(String, String)> {
        let cat = self.active_catalog();
        let mut keys: Vec<&str> = cat
            .collations()
            .filter(|c| {
                spg_sql::namespace::is_qualified(&c.key) && cat.in_schema_here(&c.key, schema)
            })
            .map(|c| c.key.as_str())
            .collect();
        keys.sort_by_key(|k| cat.oid_of(OidClass::Collation, k));
        keys.into_iter()
            .map(|k| {
                let mark = super::drop_schema::COLLATION_MARK;
                (format!("{mark}{k}"), display_key(k))
            })
            .collect()
    }
}
