//! `ALTER {TABLE | VIEW | MATERIALIZED VIEW | SEQUENCE | TYPE | FUNCTION} … SET
//! SCHEMA`: the object moves and keeps its OID, and what refers to it keeps
//! working, as on PostgreSQL 18.6 (measured). A move to the schema it is
//! already in does nothing.

use alloc::format;
use alloc::string::String;

use spg_sql::ast::AlterObjectKind;
use spg_sql::namespace::{bare_of, qualified_key};

use crate::{Engine, EngineError, QueryResult};

fn refused(msg: String) -> EngineError {
    EngineError::Unsupported(msg)
}

fn owned_sequence(bare: &str, table: &str) -> EngineError {
    refused(format!(
        "cannot move an owned sequence into another schema\n\
         DETAIL:  Sequence \"{bare}\" is linked to table \"{}\".",
        bare_of(table)
    ))
}

impl Engine {
    /// 9.0.0 (C9) — `ALTER TABLE t SET SCHEMA s`: the relation moves.
    /// PostgreSQL 18.6 refuses a schema that does not exist and a move
    /// onto a name the target schema already holds.
    pub(super) fn alter_set_schema(&mut self, tbl: &str, target: &str) -> Result<(), EngineError> {
        self.refuse_temporary_move(None, target)?;
        if !self.active_catalog().schema_exists(target) {
            return Err(crate::schema_acl::schema_missing(target));
        }
        // the table's key and the one it moves to, a created database's included
        let cat = self.active_catalog();
        let tbl: String = cat
            .get(tbl)
            .map_or_else(|| tbl.into(), |t| t.schema().name.clone());
        self.refuse_temporary_move(Some(&tbl), target)?;
        let cat = self.active_catalog();
        let bare = bare_of(&tbl);
        let moved = cat
            .in_this_database(&qualified_key(target, bare))
            .into_owned();
        if moved != tbl
            && (cat.get(&moved).is_some()
                || cat.view(&moved).is_some()
                || cat.sequences_all().contains_key(&moved))
        {
            return Err(EngineError::Unsupported(alloc::format!(
                "relation \"{bare}\" already exists in schema \"{target}\""
            )));
        }
        self.active_catalog_mut()
            .rename_table(&tbl, &moved)
            .map_err(EngineError::Storage)?;
        self.follow_table_move(&tbl, &moved)
    }

    pub(crate) fn exec_move_object(
        &mut self,
        kind: AlterObjectKind,
        name: &str,
        args: Option<&[String]>,
        schema: &str,
    ) -> Result<QueryResult, EngineError> {
        self.refuse_temporary_move(None, schema)?;
        if !self.active_catalog().schema_exists(schema) {
            return Err(crate::schema_acl::schema_missing(schema));
        }
        match kind {
            AlterObjectKind::Type => self.move_type(name, schema)?,
            AlterObjectKind::Function => self.move_function(name, args, schema)?,
            _ => self.move_relation(kind, name, schema)?,
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: self.catalog_change_is_committed(),
        })
    }

    /// PostgreSQL 18.6 moves nothing into the session's temporary
    /// namespace (`target`) or out of it (the relation stored at `key`).
    fn refuse_temporary_move(&self, key: Option<&str>, target: &str) -> Result<(), EngineError> {
        let into = target == "pg_temp" || self.made_temp_namespace().as_deref() == Some(target);
        let out_of =
            key.is_some_and(|k| bare_of(k).starts_with(spg_storage::Catalog::TEMP_NAME_MARKER));
        if into || out_of {
            return Err(EngineError::Raised {
                sqlstate: "0A000".into(),
                message: String::from("cannot move objects into or out of temporary schemas"),
            });
        }
        Ok(())
    }

    /// The schema `ALTER … SET SCHEMA` moves an object other than a relation
    /// into: one that exists, and never the temporary namespace, which
    /// PostgreSQL 18.6 refuses to move anything into.
    pub(crate) fn set_schema_target(&self, schema: &str) -> Result<(), EngineError> {
        self.refuse_temporary_move(None, schema)?;
        if !self.active_catalog().schema_exists(schema) {
            return Err(crate::schema_acl::schema_missing(schema));
        }
        Ok(())
    }

    fn key_in(&self, schema: &str, bare: &str) -> String {
        self.qualified_creation_key(&qualified_key(schema, bare))
    }

    fn move_relation(
        &mut self,
        kind: AlterObjectKind,
        name: &str,
        schema: &str,
    ) -> Result<(), EngineError> {
        use AlterObjectKind as K;
        let cat = self.active_catalog();
        // a serial column's sequence is linked to its table and never moves
        let written = cat.path_key(name).unwrap_or_else(|| String::from(name));
        let serial = crate::sequence::implicit_sequences(cat).into_iter();
        if let Some(def) = serial
            .filter(|_| kind == K::Sequence)
            .find(|d| d.name == written)
            && let Some((table, _)) = &def.owned_by
        {
            return Err(owned_sequence(bare_of(&written), table));
        }
        let key = match kind {
            K::View => cat.view(name).map(|v| v.name.clone()),
            K::MaterializedView => cat
                .materialized_views()
                .contains_key(name)
                .then(|| String::from(name)),
            _ => cat
                .path_key(name)
                .filter(|k| cat.sequences_all().contains_key(k)),
        };
        let key = key.ok_or_else(|| {
            EngineError::Storage(spg_storage::StorageError::TableNotFound {
                name: String::from(name),
            })
        })?;
        self.refuse_temporary_move(Some(&key), schema)?;
        let cat = self.active_catalog();
        let bare = String::from(bare_of(&key));
        let new_key = self.key_in(schema, &bare);
        if new_key == key {
            return Ok(());
        }
        if let Some((table, _)) = cat
            .sequences_all()
            .get(&key)
            .and_then(|s| s.owned_by.as_ref())
        {
            return Err(owned_sequence(&bare, table));
        }
        let taken = cat.get(&new_key).is_some()
            || cat.view(&new_key).is_some()
            || cat.sequences_all().contains_key(&new_key);
        if taken {
            return Err(refused(format!(
                "relation \"{bare}\" already exists in schema \"{schema}\""
            )));
        }
        let cat = self.active_catalog_mut();
        match kind {
            K::View => cat.rename_view(&key, &new_key)?,
            K::MaterializedView => cat.rename_materialized_view(&key, &new_key)?,
            _ => return self.rename_sequence(&key, &new_key),
        }
        self.rewrite_view_bodies_for_rename(&key, &new_key);
        Ok(())
    }

    fn move_type(&mut self, name: &str, schema: &str) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let key = cat
            .user_type_key(name)
            .ok_or_else(|| refused(format!("type \"{name}\" does not exist")))?;
        let bare = String::from(bare_of(&key));
        let new_key = self.key_in(schema, &bare);
        if new_key == key {
            return Ok(());
        }
        let written = spg_sql::namespace::written_key(&new_key);
        if cat.user_type_key(&written).is_some_and(|k| k == new_key) {
            return Err(refused(format!(
                "type \"{bare}\" already exists in schema \"{schema}\""
            )));
        }
        let views = self.views_casting_to(&key, Some(&new_key));
        let before = self.active_catalog().clone();
        self.active_catalog_mut().rename_type(&key, &new_key);
        self.store_view_bodies(views);
        self.follow_type_rename(&before, &key, &new_key);
        Ok(())
    }

    fn move_function(
        &mut self,
        name: &str,
        args: Option<&[String]>,
        schema: &str,
    ) -> Result<(), EngineError> {
        let key = self
            .routine_or_builtin(name, args)?
            .ok_or_else(|| crate::drop_routine::function_missing(name, args))?;
        let def = self.active_catalog().functions().get(&key).cloned();
        let views = def
            .as_ref()
            .map(|f| self.views_calling_renamed(&key, schema, f.bare_name()));
        let before = self.active_catalog().clone();
        if let Some(moved) = self.active_catalog_mut().move_function(&key, schema) {
            self.store_view_bodies(views.unwrap_or_default());
            if let Some(f) = &def {
                self.follow_function_rename(&before, &key, schema, f.bare_name());
            }
            self.give_back_builtin(&moved);
            return Ok(());
        }
        let def = def.expect("routine_key found it");
        if spg_sql::namespace::schema_of(&def.name) == schema {
            return Ok(());
        }
        Err(refused(format!(
            "function {}({}) already exists in schema \"{schema}\"",
            bare_of(&def.name),
            crate::system_catalog::canonical_arg_types(&def.args_repr)
        )))
    }
}
