//! The name a temporary relation is known by in its session.

use alloc::string::String;

use crate::{Engine, EngineError};

impl Engine {
    /// The bare name a temporary relation takes, from the key `CREATE`
    /// placed it at: a written schema is refused as on PostgreSQL 18.6, and
    /// the search path plays no part, the temporary namespace coming first
    /// on it.
    pub(super) fn temp_logical(
        &self,
        key: &str,
        written_qualified: bool,
    ) -> Result<String, EngineError> {
        if written_qualified {
            return Err(EngineError::Unsupported(String::from(
                "cannot create temporary relation in non-temporary schema",
            )));
        }
        Ok(String::from(spg_sql::namespace::bare_of(key)))
    }

    /// The key the relation stored at `old` takes renamed to `new`: in its
    /// schema, and a temporary one in the session's temporary namespace (it
    /// left it for `public`, made permanent).
    pub(crate) fn renamed_relation_key(old: &str, new: &str) -> String {
        let bare = spg_sql::namespace::bare_of(old);
        let prefix = bare
            .strip_prefix(spg_storage::Catalog::TEMP_NAME_MARKER)
            .and_then(|rest| rest.split_once("__"))
            .map_or(0, |(id, _)| {
                spg_storage::Catalog::TEMP_NAME_MARKER.len() + id.len() + 2
            });
        let at = old.len() - bare.len();
        alloc::format!("{}{}{new}", &old[..at], &bare[..prefix])
    }

    /// After a rename from `old` to `new`, the session's list of its temporary relations follows.
    pub(crate) fn follow_temp_rename(&mut self, old: &str, new: &str) {
        let (from, to) = (
            spg_storage::shown_relname(old),
            spg_storage::shown_relname(new),
        );
        if from == spg_sql::namespace::relname(old) {
            return;
        }
        let (from, to) = (String::from(from), String::from(to));
        let bag = self.sess_mut();
        for set in [
            &mut bag.temp_tables,
            &mut bag.temp_sequences,
            &mut bag.temp_views,
        ] {
            if set.remove(&from) {
                set.insert(to.clone());
            }
        }
    }

    /// A name written in `pg_temp` (or the session's own `pg_temp_N`), or
    /// written bare while `pg_temp` leads the search path, is a temporary
    /// relation's: the schema comes off, and the caller makes it temporary,
    /// as `CREATE TABLE pg_temp.t` is `CREATE TEMP TABLE t` on PostgreSQL.
    pub(crate) fn take_temp_schema(&self, name: &mut String, qualified: &mut bool) -> bool {
        if !spg_sql::namespace::is_qualified(name) {
            return !*qualified && self.path_creates_in_temp();
        }
        let (schema, bare) = spg_sql::namespace::split_key(name);
        if schema != "pg_temp" && self.made_temp_namespace().as_deref() != Some(schema) {
            return false;
        }
        *name = String::from(bare);
        *qualified = false;
        true
    }

    /// The relation being created is absent from the temporary namespace lookup.
    pub(super) fn bind_temp_self_references(
        &self,
        keys: &mut [spg_sql::ast::ForeignKeyConstraint],
        logical: &str,
        stored: &str,
    ) {
        let own_schema = self.made_temp_namespace();
        for key in keys {
            let (schema, name) = spg_sql::namespace::split_key(&key.parent_table);
            if name == logical && (schema == "pg_temp" || Some(schema) == own_schema.as_deref()) {
                key.parent_table = String::from(stored);
            }
        }
    }

    /// Does a view body read one of the session's temporary relations? Such
    /// a view is temporary itself on PostgreSQL 18.6, whatever CREATE said:
    /// SPG kept it after the relation it read was gone with the session.
    pub(crate) fn view_reads_temp(&self, body: &spg_sql::ast::SelectStatement) -> bool {
        let mut sel = body.clone();
        super::view_dependents::key_relations(&mut sel, self.active_catalog());
        let mut found = false;
        crate::qualify::for_each_relation_ref(&mut sel, &[], &mut |t, ctes| {
            found |= !ctes.contains(&t.name)
                && spg_sql::namespace::bare_of(&t.name)
                    .starts_with(spg_storage::Catalog::TEMP_NAME_MARKER);
        });
        found
    }

    /// PostgreSQL's notice for a view made temporary by what it reads.
    pub(crate) fn note_temporary_view(&mut self, name: &str) {
        let bare = spg_sql::namespace::bare_of(name);
        self.notice(alloc::format!("view \"{bare}\" will be a temporary view"));
    }

    /// Only a relation goes in the temporary namespace here: a function,
    /// type or other object written in `pg_temp`, or written bare while
    /// `pg_temp` leads the search path, is refused, where it was made
    /// permanent in a schema of that name or in the next schema on the path,
    /// outliving the session. So is a materialized view. A statement a
    /// release before this one logged replays as it ran there.
    pub(crate) fn refuse_pg_temp_object(
        &self,
        stmt: &spg_sql::ast::Statement,
    ) -> Result<(), EngineError> {
        use spg_sql::ast::Statement as S;
        if crate::replay_mode::older_release() {
            return Ok(());
        }
        let (name, kind) = match stmt {
            S::CreateAggregate { name, .. } => (name.as_str(), "aggregates"),
            S::CreateCollation { name, .. } => (name.as_str(), "collations"),
            S::CreateConversion { name, .. } => (name.as_str(), "conversions"),
            S::CreateDomain(s) => (s.name.as_str(), "domains"),
            S::CreateFunction(s) => (s.name.as_str(), "functions"),
            S::CreateMaterializedView(s) if !s.as_plain_table => {
                (s.name.as_str(), "materialized views")
            }
            S::CreateOperator(s) => (s.name.as_str(), "operators"),
            S::CreateStatistics {
                name: Some(name), ..
            } => (name.as_str(), "statistics objects"),
            S::CreateTsConfig { name, .. } => (name.as_str(), "text search configurations"),
            S::CreateTsDictionary { name, .. } => (name.as_str(), "text search dictionaries"),
            S::CreateType(s) => (s.name.as_str(), "types"),
            _ => return Ok(()),
        };
        let schema = match name.split_once(spg_sql::namespace::SEP) {
            Some((schema, _)) => schema,
            None => name.split_once('.').map_or("", |(schema, _)| schema),
        };
        let temp = match schema {
            "" => self.path_creates_in_temp(),
            s => s == "pg_temp" || s.starts_with("pg_temp_"),
        };
        if temp {
            return Err(EngineError::Raised {
                sqlstate: "0A000".into(),
                message: alloc::format!("temporary {kind} are not supported"),
            });
        }
        Ok(())
    }

    /// Whether a bare name a CREATE writes lands in the temporary
    /// namespace: `pg_temp` is the first schema of the path names resolve
    /// on that exists, as on PostgreSQL 18.6, which skips the missing ones
    /// and those the role may not use. A statement a release before this
    /// one logged made it in the next schema on the path, and replays so.
    pub(crate) fn path_creates_in_temp(&self) -> bool {
        if crate::replay_mode::older_release() {
            return false;
        }
        let cat = self.active_catalog();
        let (path, slot) = (cat.effective_search_path(), cat.effective_temp_slot());
        let own = self.made_temp_namespace();
        for (i, s) in path.iter().enumerate() {
            if slot == Some(i) || own.as_deref() == Some(s.as_str()) {
                return true;
            }
            if cat.schema_exists(s) {
                return false;
            }
        }
        slot.is_some()
    }
}
