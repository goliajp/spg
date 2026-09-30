//! `CREATE [DEFAULT] CONVERSION`, `DROP CONVERSION` and the `ALTER
//! CONVERSION` forms. A conversion lives in a schema; its function must be
//! one of PostgreSQL's built-in conversion functions (a user cannot write
//! one: they are C functions), and must convert between the two encodings
//! the statement names.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{AlterObjectKind, Statement};
use spg_sql::namespace::{SEP, bare_of, display_key, qualified_key, schema_of, split_key};
use spg_storage::ConversionDef;

use crate::encodings::{encoding_id, encoding_name};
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

pub(super) fn shown(name: &str) -> String {
    name.replace(SEP, ".")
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
        self.creation_key(&qualified_key(schema, bare), true)
    }

    /// The conversion `name` names: in its written schema, else the first
    /// on the search path holding one, `pg_catalog`'s built-in ones first.
    /// `Err` names a written schema that does not exist.
    fn find_conversion(&self, name: &str) -> Result<Option<Found>, String> {
        let cat = self.active_catalog();
        let (schema, bare) = written(name);
        let builtin =
            || crate::system_catalog::builtin_conversion(bare).map(|(o, n)| Found::Builtin(o, n));
        if schema.is_none_or(|s| s == "pg_catalog")
            && let Some(found) = builtin()
        {
            return Ok(Some(found));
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

    /// A conversion `ALTER` may change: one made here.
    fn user_conversion(&self, name: &str) -> Result<String, EngineError> {
        match self.conversion_named(name)? {
            Found::User(key) => Ok(key),
            Found::Builtin(_, name) => Err(refused(format!(
                "built-in conversion {name} cannot be altered"
            ))),
        }
    }

    fn exec_create_conversion(
        &mut self,
        name: &str,
        is_default: bool,
        (source, destination): (&str, &str),
        function: &str,
    ) -> Result<QueryResult, EngineError> {
        let encoding = |which: &str, e: &str| {
            encoding_id(e)
                .ok_or_else(|| refused(format!("{which} encoding \"{e}\" does not exist")))
        };
        let (src, dst) = (
            encoding("source", source)?,
            encoding("destination", destination)?,
        );
        if src == 0 || dst == 0 {
            return Err(refused(String::from(
                "encoding conversion to or from \"SQL_ASCII\" is not supported",
            )));
        }
        let (fn_schema, fn_bare) = written(function);
        let (_, from, to) = conversion_proc(fn_schema, fn_bare).ok_or_else(|| {
            refused(format!(
                "function {}(integer, integer, cstring, internal, integer, boolean) does not exist",
                shown(function)
            ))
        })?;
        let (src_name, dst_name) = (canonical(src), canonical(dst));
        for (which, expected, got) in [("source", from, src_name), ("destination", to, dst_name)] {
            if expected != got {
                return Err(refused(format!(
                    "expected {which} encoding \"{expected}\", but got \"{got}\""
                )));
            }
        }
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
        if cat.conversion(&key).is_some() {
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
                    keys.push(key);
                    continue;
                }
                Ok(Some(Found::Builtin(_, name))) => {
                    return Err(refused(format!(
                        "cannot drop conversion {name} because it is required by the database system"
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
        if !self.active_catalog_mut().rekey_conversion(key, new_key) {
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

    fn conversion_done(&self) -> QueryResult {
        QueryResult::CommandOk {
            affected: 0,
            modified_catalog: self.catalog_change_is_committed(),
        }
    }
}

fn canonical(id: i32) -> &'static str {
    encoding_name(i64::from(id)).expect("an id encoding_id gave")
}

/// A built-in conversion function by name; they are all in `pg_catalog`.
fn conversion_proc(schema: Option<&str>, bare: &str) -> Option<(i64, &'static str, &'static str)> {
    if schema.is_some_and(|s| s != "pg_catalog") {
        return None;
    }
    crate::system_catalog::conversion_proc(bare)
}
