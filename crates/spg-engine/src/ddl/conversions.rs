//! `CREATE [DEFAULT] CONVERSION`, `DROP CONVERSION` and the `ALTER CONVERSION`
//! forms. A conversion lives in a schema; its function is one of PostgreSQL's
//! built-in ones (C functions) converting between the named encodings.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{AlterObjectKind, Statement};
use spg_sql::namespace::{SEP, bare_of, display_key, qualified_key, schema_of, split_key};
use spg_storage::ConversionDef;

use super::builtin_objects::FIRST_UNPINNED_OID;
use super::owner_checks::{Owned, written as shown};
use crate::{Engine, EngineError, QueryResult};

fn refused(msg: String) -> EngineError {
    EngineError::Unsupported(msg)
}

/// A name as the client wrote it: its schema when one was written.
pub(super) fn written(name: &str) -> (Option<&str>, &str) {
    match name.rsplit_once(SEP) {
        Some((schema, bare)) => (Some(schema_of_written(schema)), bare),
        None => (None, name),
    }
}

/// The schema part of `db<SEP>schema`, or the whole of a bare schema.
fn schema_of_written(s: &str) -> &str {
    s.rsplit_once(SEP).map_or(s, |(_, schema)| schema)
}

/// A conversion a name resolves to.
pub(crate) enum Found {
    /// One `CREATE CONVERSION` made, by key.
    User(String),
    /// One of PostgreSQL's, by oid and name.
    Builtin(i64, &'static str),
}

impl Engine {
    pub(crate) fn exec_conversion_statement(
        &mut self,
        stmt: &Statement,
    ) -> Result<QueryResult, EngineError> {
        match stmt {
            Statement::CreateConversion {
                name,
                is_default,
                source,
                destination,
                function,
            } => self.exec_create_conversion(name, *is_default, (source, destination), function),
            Statement::DropObjects {
                kind: AlterObjectKind::Conversion,
                names,
                if_exists,
                cascade: _,
            } => self.exec_drop_conversions(names, *if_exists),
            Statement::AlterObjectSetSchema {
                kind: AlterObjectKind::Conversion,
                name,
                schema,
                ..
            } => {
                self.set_conversion_schema(name, schema)?;
                Ok(self.conversion_done())
            }
            other => Err(refused(format!("cannot perform {other}"))),
        }
    }

    /// The key conversion `bare` has in `schema`.
    fn conversion_key_in(&self, schema: &str, bare: &str) -> String {
        if schema == "pg_catalog" {
            return super::builtin_objects::catalog_key(bare);
        }
        self.creation_key(&qualified_key(schema, bare), true)
    }

    /// The conversion `name` names: in its written schema, else the first
    /// on the search path holding one, `pg_catalog`'s built-in ones first.
    /// `Err` names a written schema that does not exist.
    fn find_conversion(&self, name: &str) -> Result<Option<Found>, String> {
        let cat = self.active_catalog();
        let (schema, bare) = written(name);
        if schema.is_none_or(|s| s == "pg_catalog") {
            if let Some(c) = crate::system_catalog::builtin_conversion(cat, bare) {
                return Ok(Some(Found::Builtin(c.0, c.1)));
            }
            let key = self.conversion_key_in("pg_catalog", bare);
            if cat.conversion(&key).is_some() {
                return Ok(Some(Found::User(key)));
            }
        }
        if let Some(schema) = schema {
            if !cat.schema_exists(schema) {
                return Err(format!("schema \"{schema}\" does not exist"));
            }
            let key = self.conversion_key_in(schema, bare);
            return Ok(cat.conversion(&key).is_some().then_some(Found::User(key)));
        }
        // a session that never set a path searches `public`
        let mut path = cat.effective_search_path();
        if path.is_empty() {
            path.push(String::from(spg_sql::namespace::PUBLIC));
        }
        Ok(path
            .iter()
            .filter(|s| cat.schema_exists(s))
            .map(|s| self.conversion_key_in(s, bare))
            .find(|k| cat.conversion(k).is_some())
            .map(Found::User))
    }

    /// The conversion `name` names, or PostgreSQL's error for it.
    pub(crate) fn conversion_named(&self, name: &str) -> Result<Found, EngineError> {
        self.find_conversion(name)
            .map_err(refused)?
            .ok_or_else(|| refused(format!("conversion \"{}\" does not exist", shown(name))))
    }

    fn exec_create_conversion(
        &mut self,
        name: &str,
        is_default: bool,
        (source, destination): (&str, &str),
        function: &str,
    ) -> Result<QueryResult, EngineError> {
        let (fn_schema, fn_bare) = written(function);
        let (src_name, dst_name) = crate::system_catalog::check_conversion(
            (fn_schema, fn_bare, &shown(function)),
            source,
            destination,
        )
        .map_err(refused)?;
        let key = match written(name) {
            (Some(schema), bare) => {
                if !self.active_catalog().schema_exists(schema) {
                    return Err(crate::schema_acl::schema_missing(schema));
                }
                self.conversion_key_in(schema, bare)
            }
            (None, bare) => self.creation_key(bare, false),
        };
        let cat = self.active_catalog();
        let builtin = split_key(&key).0 == "pg_catalog"
            && crate::system_catalog::builtin_conversion(cat, bare_of(&key)).is_some();
        if builtin || cat.conversion(&key).is_some() {
            return Err(refused(format!(
                "conversion \"{}\" already exists",
                bare_of(&key)
            )));
        }
        let schema = schema_of(&key);
        if is_default
            && cat.conversions().any(|c| {
                c.is_default
                    && schema_of(&c.key) == schema
                    && (c.source.as_str(), c.destination.as_str()) == (src_name, dst_name)
            })
        {
            return Err(refused(format!(
                "default conversion for {src_name} to {dst_name} already exists"
            )));
        }
        let owner = Some(String::from(self.current_role()));
        self.active_catalog_mut().create_conversion(ConversionDef {
            key,
            source: src_name.into(),
            destination: dst_name.into(),
            function: fn_bare.into(),
            is_default,
            owner,
        });
        Ok(self.conversion_done())
    }

    fn exec_drop_conversions(
        &mut self,
        names: &[String],
        if_exists: bool,
    ) -> Result<QueryResult, EngineError> {
        let mut keys = Vec::new();
        for name in names {
            let missing = match self.find_conversion(name) {
                Ok(Some(Found::User(key))) => {
                    self.require_written_owner(Owned::Conversion, Some(&key), name)?;
                    if self.conversion_oid(&key) < FIRST_UNPINNED_OID {
                        return Err(refused(format!(
                            "cannot drop conversion {} because it is required by the database \
                             system",
                            self.conversion_shown(&key)
                        )));
                    }
                    keys.push(key);
                    continue;
                }
                Ok(Some(Found::Builtin(_, bare))) => {
                    self.require_written_owner(Owned::Conversion, None, name)?;
                    return Err(refused(format!(
                        "cannot drop conversion {bare} because it is required by the database system"
                    )));
                }
                Ok(None) => format!("conversion \"{}\" does not exist", shown(name)),
                Err(schema_missing) => schema_missing,
            };
            if !if_exists {
                return Err(refused(missing));
            }
            self.notice(format!("{missing}, skipping"));
        }
        for key in &keys {
            self.active_catalog_mut().drop_conversion(key);
        }
        Ok(self.conversion_done())
    }

    pub(crate) fn rename_conversion(
        &mut self,
        name: &str,
        new_name: &str,
    ) -> Result<(), EngineError> {
        let key = self.user_conversion(name)?;
        let schema = split_key(&key).0;
        let new_key = match key.rfind(SEP) {
            Some(i) => format!("{}{new_name}", &key[..=i]),
            None => String::from(new_name),
        };
        self.move_conversion(&key, &new_key, new_name, schema)
    }

    fn set_conversion_schema(&mut self, name: &str, schema: &str) -> Result<(), EngineError> {
        let key = self.user_conversion(name)?;
        if !self.active_catalog().schema_exists(schema) {
            return Err(crate::schema_acl::schema_missing(schema));
        }
        let bare = bare_of(&key);
        let new_key = self.conversion_key_in(schema, bare);
        if new_key == key {
            return Ok(());
        }
        self.move_conversion(&key, &new_key, bare, schema)
    }

    fn move_conversion(
        &mut self,
        key: &str,
        new_key: &str,
        bare: &str,
        schema: &str,
    ) -> Result<(), EngineError> {
        let taken = schema == "pg_catalog"
            && crate::system_catalog::builtin_conversion(self.active_catalog(), bare).is_some();
        if taken || !self.active_catalog_mut().rekey_conversion(key, new_key) {
            return Err(refused(format!(
                "conversion \"{bare}\" already exists in schema \"{schema}\""
            )));
        }
        Ok(())
    }

    pub(crate) fn set_conversion_owner(
        &mut self,
        name: &str,
        role: &str,
    ) -> Result<(), EngineError> {
        let key = self.user_conversion(name)?;
        self.active_catalog_mut().set_conversion_owner(&key, role);
        Ok(())
    }

    /// The conversions in `schema`, marked for `DROP SCHEMA`'s listing.
    pub(crate) fn conversions_in_schema(&self, schema: &str) -> Vec<(String, String)> {
        self.active_catalog()
            .conversions()
            .filter(|c| spg_sql::namespace::is_qualified(&c.key) && schema_of(&c.key) == schema)
            .map(|c| {
                (
                    format!("{}{}", super::drop_schema::CONVERSION_MARK, c.key),
                    display_key(&c.key),
                )
            })
            .collect()
    }

    fn conversion_oid(&self, key: &str) -> i64 {
        self.active_catalog()
            .oid_of(spg_storage::OidClass::Conversion, key)
            .map_or(0, i64::from)
    }

    /// A conversion as PostgreSQL names it: bare when its name finds it.
    fn conversion_shown(&self, key: &str) -> String {
        match self.find_conversion(bare_of(key)) {
            Ok(Some(Found::User(k))) if k == key => String::from(bare_of(key)),
            _ => display_key(key),
        }
    }

    fn conversion_done(&self) -> QueryResult {
        QueryResult::CommandOk {
            affected: 0,
            modified_catalog: self.catalog_change_is_committed(),
        }
    }
}
