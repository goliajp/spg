//! `ALTER SCHEMA s RENAME TO t`: the schema and everything in it, as on
//! PostgreSQL. Each object moves the way `ALTER … SET SCHEMA` moves it;
//! a function's body is text and keeps naming the old schema, as there.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::namespace::{SEP, display_key, schema_of};

use super::drop_schema::{
    AGGREGATE_MARK, COLLATION_MARK, CONVERSION_MARK, TS_CONFIG_MARK, TYPE_MARK,
};
use crate::schema_acl::schema_missing;
use crate::{Engine, EngineError};

/// `key` with its schema part `old` replaced by `new`; a key in another
/// schema unchanged.
fn moved(key: &str, old: &str, new: &str) -> String {
    let parts: Vec<&str> = key.split(SEP).collect();
    let schema = parts.len().checked_sub(2).map(|i| parts[i]);
    if schema != Some(old) {
        return String::from(key);
    }
    let mut parts = parts;
    let i = parts.len() - 2;
    parts[i] = new;
    parts.join("\0")
}

impl Engine {
    pub(crate) fn rename_schema(&mut self, schema: &str, to: &str) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        if !cat.schema_exists(schema) {
            return Err(schema_missing(schema));
        }
        if to.len() >= 3 && to[..3].eq_ignore_ascii_case("pg_") {
            return Err(EngineError::Unsupported(format!(
                "unacceptable schema name \"{to}\"\nDETAIL:  The prefix \"pg_\" is reserved for system schemas."
            )));
        }
        if cat.schema_exists(to) {
            return Err(EngineError::Unsupported(format!(
                "schema \"{to}\" already exists"
            )));
        }
        self.require_schema_owner(schema)?;
        if spg_storage::is_builtin_schema(schema) {
            return Err(EngineError::Unsupported(format!(
                "ALTER SCHEMA {schema} RENAME TO: renaming schema {schema} is not supported"
            )));
        }
        // what is in it, listed before anything moves
        let relations = self.relations_in_schema(schema);
        let mut objects = self.functions_in_schema(schema);
        objects.extend(self.types_in_schema(schema));
        objects.extend(self.conversions_in_schema(schema));
        objects.extend(self.collations_in_schema(schema));
        objects.extend(self.ts_configs_in_schema(schema));
        objects.extend(self.aggregates_in_schema(schema));
        let stats: Vec<String> = self
            .active_catalog()
            .statistics_ext()
            .iter()
            .filter(|s| spg_sql::namespace::is_qualified(&s.name) && schema_of(&s.name) == schema)
            .map(|s| s.name.clone())
            .collect();
        self.active_catalog_mut()
            .rename_schema(schema, to)
            .map_err(EngineError::Storage)?;
        let moved_relations = self.move_schema_relations(&relations, schema, to)?;
        self.move_schema_objects(&objects, schema, to);
        let cat = self.active_catalog_mut();
        for key in stats {
            cat.rekey_statistics_ext(&key, &moved(&key, schema, to));
        }
        for (old, new) in &moved_relations {
            self.rewrite_view_bodies_for_rename(old, new);
        }
        self.retarget_sequence_defaults(schema, to);
        Ok(())
    }

    /// Sequences, then tables and materialized views, then views: a table
    /// carries what names it (children, OWNED BY, triggers, rules,
    /// statistics) along. The pairs moved, old key first.
    fn move_schema_relations(
        &mut self,
        relations: &[String],
        schema: &str,
        to: &str,
    ) -> Result<Vec<(String, String)>, EngineError> {
        let cat = self.active_catalog();
        let (mut seqs, mut tables, mut views) = (Vec::new(), Vec::new(), Vec::new());
        for key in relations {
            let pair = (key.clone(), moved(key, schema, to));
            if cat.sequences_all().contains_key(key) {
                seqs.push(pair);
            } else if cat.views_all().contains_key(key) {
                views.push(pair);
            } else {
                tables.push(pair);
            }
        }
        for (old, new) in &seqs {
            self.active_catalog_mut()
                .rename_sequence(old, new)
                .map_err(EngineError::Storage)?;
        }
        for (old, new) in &tables {
            let cat = self.active_catalog_mut();
            if cat.materialized_views().contains_key(old) {
                cat.rename_materialized_view(old, new)
            } else {
                cat.rename_table(old, new)
            }
            .map_err(EngineError::Storage)?;
            let mut writes = self.shared.table_write_stats.lock();
            if let Some(stats) = writes.remove(old) {
                writes.insert(new.clone(), stats);
            }
        }
        for (old, new) in &views {
            self.active_catalog_mut()
                .rename_view(old, new)
                .map_err(EngineError::Storage)?;
        }
        Ok(seqs.into_iter().chain(tables).chain(views).collect())
    }

    /// Functions, types, conversions, collations, text search
    /// configurations and aggregates, by the marked keys `DROP SCHEMA`
    /// lists them under.
    fn move_schema_objects(&mut self, objects: &[(String, String)], schema: &str, to: &str) {
        let cat = self.active_catalog_mut();
        for (key, _) in objects {
            if let Some(k) = key.strip_prefix(TYPE_MARK) {
                cat.rename_type(k, &moved(k, schema, to));
            } else if let Some(k) = key.strip_prefix(CONVERSION_MARK) {
                cat.rekey_conversion(k, &moved(k, schema, to));
            } else if let Some(k) = key.strip_prefix(COLLATION_MARK) {
                cat.rekey_collation(k, &moved(k, schema, to));
            } else if let Some(k) = key.strip_prefix(TS_CONFIG_MARK) {
                cat.rekey_ts_config(k, &moved(k, schema, to));
            } else if let Some(k) = key.strip_prefix(AGGREGATE_MARK) {
                let name = cat.aggregate(k).map(|a| moved(&a.name, schema, to));
                if let Some(name) = name {
                    cat.rename_aggregate(k, &name);
                }
            } else {
                cat.move_function(key, to);
            }
        }
    }

    /// A default naming a sequence of the schema, `nextval('s.q'::regclass)`,
    /// names it in its new one.
    fn retarget_sequence_defaults(&mut self, schema: &str, to: &str) {
        let cat = self.active_catalog();
        let mut edits: Vec<(String, usize, String)> = Vec::new();
        for key in cat.table_names() {
            let Some(t) = cat.get_by_key(&key) else {
                continue;
            };
            for (i, c) in t.schema().columns.iter().enumerate() {
                let Some(seq) = c
                    .default_text
                    .as_deref()
                    .and_then(crate::system_catalog::nextval_target)
                else {
                    continue;
                };
                let now = moved(&seq, schema, to);
                if now != seq {
                    edits.push((
                        key.clone(),
                        i,
                        format!("nextval('{}'::regclass)", display_key(&now)),
                    ));
                }
            }
        }
        let cat = self.active_catalog_mut();
        for (key, i, text) in edits {
            if let Some(t) = cat.get_mut(&key) {
                t.schema_mut().columns[i].default_text = Some(text);
            }
        }
    }
}
