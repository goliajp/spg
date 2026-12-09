//! `ALTER SCHEMA s RENAME TO t`: the schema and everything in it, as on
//! PostgreSQL. Each object moves the way `ALTER … SET SCHEMA` moves it;
//! a function's body is text and keeps naming the old schema, as there.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::namespace::SEP;
use spg_storage::{Catalog, OidClass, OperatorDef, OperatorKey};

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
        // a release before 9.2.0 answered the rename and kept the schema
        // as it was; its log replays to what it kept
        if self.sess().older_release_statement {
            return Ok(());
        }
        let cat = self.active_catalog();
        if !cat.schema_exists(schema) {
            return Err(schema_missing(schema));
        }
        if cat.schema_exists(to) {
            return Err(EngineError::Unsupported(format!(
                "schema \"{to}\" already exists"
            )));
        }
        self.require_schema_owner(schema)?;
        // the database's CREATE is asked before the new name is judged
        self.acl_require_database_create()?;
        if to.len() >= 3 && to[..3].eq_ignore_ascii_case("pg_") {
            return Err(EngineError::Unsupported(format!(
                "unacceptable schema name \"{to}\"\nDETAIL:  The prefix \"pg_\" is reserved for system schemas."
            )));
        }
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
            .filter(|s| {
                spg_sql::namespace::is_qualified(&s.name)
                    && self.active_catalog().in_schema_here(&s.name, schema)
            })
            .map(|s| s.name.clone())
            .collect();
        let before = self.active_catalog().clone();
        self.active_catalog_mut()
            .rename_schema(schema, to)
            .map_err(EngineError::Storage)?;
        let moved_relations = self.move_schema_relations(&relations, schema, to)?;
        self.move_schema_objects(&objects, schema, to);
        self.move_schema_operators(&before, schema, to);
        let cat = self.active_catalog_mut();
        for key in stats {
            cat.rekey_statistics_ext(&key, &moved(&key, schema, to));
        }
        for (old, new) in &moved_relations {
            self.rewrite_view_bodies_for_rename(old, new);
        }
        self.follow_sequence_moves(&before, &moved_relations);
        self.rename_schema_in_expressions(schema, to);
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
        if !seqs.is_empty() {
            self.write_out_draws();
        }
        for (old, new) in &seqs {
            self.active_catalog_mut()
                .rename_sequence(old, new)
                .map_err(EngineError::Storage)?;
            self.draws_renamed(old, new);
        }
        for (old, new) in &tables {
            let cat = self.active_catalog_mut();
            if cat.materialized_views().contains_key(old) {
                cat.rename_materialized_view(old, new)
            } else {
                cat.rename_table(old, new)
            }
            .map_err(EngineError::Storage)?;
            self.shared.move_table_stats(old, new);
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

    /// The operators in the schema move with it, and what an operator
    /// names there follows: its function, operand types, commutator and
    /// negator, as PostgreSQL 18.6 holds them by oid; `before` is the
    /// catalog the function keys were written in.
    fn move_schema_operators(&mut self, before: &Catalog, schema: &str, to: &str) {
        let follow = |name: &String| moved(name, schema, to);
        let cat = self.active_catalog();
        let changes: Vec<(OperatorKey, OperatorKey, OperatorDef)> = (cat.user_operators())
            .filter_map(|(key, def)| {
                let now = (follow(&key.0), follow(&key.1), follow(&key.2));
                let mut d = def.clone();
                // a function keeps its number through the move, not its key
                let function = (before.oid_of(OidClass::Function, &def.function))
                    .and_then(|oid| cat.object_for_oid(OidClass::Function, oid));
                if let Some(f) = function {
                    d.function = String::from(f);
                }
                d.commutator = d.commutator.as_ref().map(follow);
                d.negator = d.negator.as_ref().map(follow);
                (now != *key || d != *def).then(|| (key.clone(), now, d))
            })
            .collect();
        let cat = self.active_catalog_mut();
        for (key, now, def) in changes {
            // a key already taken keeps its own operator, and this one stays
            let at = if now == key || cat.rekey_user_operator(&key, now.clone()) {
                now
            } else {
                key
            };
            cat.set_user_operator(at, def);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_operator_whose_new_key_is_taken_leaves_the_holder_alone() {
        let mut e = Engine::new();
        for sql in [
            "create schema o",
            "create function o.plus(int, int) returns int language sql immutable return $1 + $2",
            "create operator o.### (leftarg = int, rightarg = int, function = o.plus)",
        ] {
            e.execute(sql).unwrap();
        }
        let (key, def) = (e.active_catalog().user_operators())
            .map(|(k, d)| (k.clone(), d.clone()))
            .next()
            .unwrap();
        let taken = (moved(&key.0, "o", "o2"), key.1.clone(), key.2.clone());
        let holder = OperatorDef {
            function: String::from("holder"),
            ..def
        };
        (e.active_catalog_mut()).set_user_operator(taken.clone(), holder.clone());
        e.execute("alter schema o rename to o2").unwrap();
        let cat = e.active_catalog();
        assert_eq!(cat.user_operator(&taken), Some(&holder));
        let stayed = cat.user_operator(&key).map(|d| d.function.as_str());
        assert!(stayed.is_some_and(|f| f.starts_with("o2")), "{stayed:?}");
    }
}
