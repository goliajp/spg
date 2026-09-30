//! `CREATE`, `DROP` and `ALTER COLLATION`. A collation made here is performed
//! as one SPG has (libc locale, ICU tag or builtin), its `performed_as`; a
//! column keeps that name and the OID, an expression resolves it when run.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_sql::ast::Statement;
use spg_sql::namespace::{SEP, bare_of, qualified_key, split_key};
use spg_storage::{CollationDef, OidClass};

use super::collation_options::{Described, describe};
use crate::collation_catalog::PG_COLLATIONS;
use crate::{Engine, EngineError, QueryResult};

pub(super) fn refused(msg: String) -> EngineError {
    EngineError::Unsupported(msg)
}

/// A name as the client wrote it: its schema when one was written.
fn written(name: &str) -> (Option<&str>, &str) {
    match name.rsplit_once(SEP) {
        Some((schema, bare)) => (
            Some(schema.rsplit_once(SEP).map_or(schema, |(_, s)| s)),
            bare,
        ),
        None => (None, name),
    }
}

fn shown(name: &str) -> String {
    name.replace(SEP, ".")
}

/// A collation a name resolves to.
pub(crate) enum Found {
    /// One `CREATE COLLATION` made, by key.
    User(String),
    /// One of PostgreSQL's that this build performs, by oid and name.
    Builtin(u32, &'static str),
}

type BuiltinRow = (
    u32,
    &'static str,
    &'static str,
    bool,
    i32,
    Option<&'static str>,
    Option<&'static str>,
    Option<&'static str>,
    Option<&'static str>,
    Option<&'static str>,
);

/// A collation `CREATE COLLATION` made in `public`, written with its
/// schema; a built-in of the same name is the one the bare name finds.
pub(crate) fn written_collation(cat: &spg_storage::Catalog, name: &str) -> Option<String> {
    let user = !spg_sql::namespace::is_qualified(name)
        && cat.collation(name).is_some()
        && builtin(name).is_none();
    user.then(|| spg_sql::namespace::written_key(name))
}

/// A built-in collation by its exact name, when this build performs it.
pub(crate) fn builtin(name: &str) -> Option<&'static BuiltinRow> {
    PG_COLLATIONS
        .iter()
        .find(|r| r.1 == name && (r.2 == "d" || crate::collate::is_builtin(r.1)))
}

/// How a collation that uses `for encoding` in its messages is named.
fn exists_message(bare: &str, encoding: i32) -> String {
    if encoding == -1 {
        format!("collation \"{bare}\" already exists")
    } else {
        format!("collation \"{bare}\" for encoding \"UTF8\" already exists")
    }
}

fn missing_message(name: &str) -> String {
    format!(
        "collation \"{}\" for encoding \"UTF8\" does not exist",
        shown(name)
    )
}

impl Engine {
    pub(crate) fn exec_collation_statement(
        &mut self,
        stmt: &Statement,
    ) -> Result<QueryResult, EngineError> {
        match stmt {
            Statement::CreateCollation {
                name,
                if_not_exists,
                options,
                from,
            } => self.exec_create_collation(name, *if_not_exists, options, from.as_deref()),
            Statement::DropObjects {
                names,
                if_exists,
                cascade,
                ..
            } => self.exec_drop_collations(names, *if_exists, *cascade),
            Statement::AlterObjectSetSchema { name, schema, .. } => {
                self.set_collation_schema(name, schema)?;
                Ok(self.collation_done())
            }
            Statement::RefreshCollationVersion(name) => {
                self.require_collation_owner(&self.collation_named(name)?, Some(name))?;
                self.notice(String::from("version has not changed"));
                Ok(self.collation_done())
            }
            other => Err(refused(format!("cannot perform {other}"))),
        }
    }

    fn collation_key_in(&self, schema: &str, bare: &str) -> String {
        self.creation_key(&qualified_key(schema, bare), true)
    }

    pub(super) fn search_path_or_public(&self) -> Vec<String> {
        let mut path = self.active_catalog().effective_search_path();
        if path.is_empty() {
            path.push(String::from(spg_sql::namespace::PUBLIC));
        }
        path
    }

    /// The collation `name` names: `pg_catalog`'s first, then its written
    /// schema or the search path. `Err` names a missing written schema.
    fn find_collation(&self, name: &str) -> Result<Option<Found>, String> {
        let cat = self.active_catalog();
        let (schema, bare) = written(name);
        if schema.is_none_or(|s| s == "pg_catalog")
            && let Some(row) = builtin(bare)
        {
            return Ok(Some(Found::Builtin(row.0, row.1)));
        }
        if let Some(schema) = schema {
            if !cat.schema_exists(schema) {
                return Err(format!("schema \"{schema}\" does not exist"));
            }
            let key = self.collation_key_in(schema, bare);
            return Ok(cat.collation(&key).is_some().then_some(Found::User(key)));
        }
        Ok(self
            .search_path_or_public()
            .iter()
            .filter(|s| cat.schema_exists(s))
            .map(|s| self.collation_key_in(s, bare))
            .find(|k| cat.collation(k).is_some())
            .map(Found::User))
    }

    pub(crate) fn collation_named(&self, name: &str) -> Result<Found, EngineError> {
        self.find_collation(name)
            .map_err(refused)?
            .ok_or_else(|| refused(missing_message(name)))
    }

    /// A collation `ALTER` may change: one made here.
    fn user_collation(&self, name: &str) -> Result<String, EngineError> {
        let found = self.collation_named(name)?;
        self.require_collation_owner(&found, None)?;
        match found {
            Found::User(key) => Ok(key),
            Found::Builtin(_, name) => Err(refused(format!(
                "built-in collation {} cannot be altered",
                crate::eval::strings::pg_quote_ident(name)
            ))),
        }
    }

    /// The names this statement may write for a collation made here.
    pub(crate) fn statement_collation_names(&self) -> crate::collate::names::Names {
        let cat = self.active_catalog();
        if cat.collations().next().is_none() {
            return Vec::new();
        }
        let mut names: crate::collate::names::Names = cat
            .collations()
            .map(|c| {
                let (schema, bare) = split_key(&c.key);
                (format!("{schema}{SEP}{bare}"), c.performed_as.clone())
            })
            .collect();
        for schema in self.search_path_or_public() {
            for c in cat.collations() {
                let (s, bare) = split_key(&c.key);
                if s == schema && builtin(bare).is_none() && !names.iter().any(|(n, _)| n == bare) {
                    names.push((String::from(bare), c.performed_as.clone()));
                }
            }
        }
        names
    }

    fn exec_create_collation(
        &mut self,
        name: &str,
        if_not_exists: bool,
        options: &[(String, String)],
        from: Option<&str>,
    ) -> Result<QueryResult, EngineError> {
        let described = match from {
            Some(from) => self.copied_collation(from)?,
            None => describe(name, options)?,
        };
        let key = match written(name) {
            (Some(schema), bare) => {
                if !self.active_catalog().schema_exists(schema) {
                    return Err(crate::schema_acl::schema_missing(schema));
                }
                self.collation_key_in(schema, bare)
            }
            (None, bare) => self.creation_key(bare, false),
        };
        if self.active_catalog().collation(&key).is_some() {
            let msg = exists_message(bare_of(&key), described.encoding);
            if if_not_exists {
                self.notice(format!("{msg}, skipping"));
                return Ok(self.collation_done());
            }
            return Err(refused(msg));
        }
        let owner = Some(String::from(self.current_role()));
        self.active_catalog_mut().create_collation(CollationDef {
            key,
            provider: described.provider,
            deterministic: described.deterministic,
            encoding: described.encoding,
            collate: described.collate,
            ctype: described.ctype,
            locale: described.locale,
            version: described.version,
            owner,
            performed_as: described.performed_as,
        });
        Ok(self.collation_done())
    }

    fn copied_collation(&self, from: &str) -> Result<Described, EngineError> {
        if from == "default" {
            return Err(refused(String::from(
                "collation \"default\" cannot be copied",
            )));
        }
        Ok(match self.collation_named(from)? {
            Found::User(key) => {
                let c = self.active_catalog().collation(&key).expect("found");
                Described {
                    provider: c.provider,
                    deterministic: c.deterministic,
                    encoding: c.encoding,
                    collate: c.collate.clone(),
                    ctype: c.ctype.clone(),
                    locale: c.locale.clone(),
                    version: c.version.clone(),
                    performed_as: c.performed_as.clone(),
                }
            }
            Found::Builtin(_, name) => {
                let r = builtin(name).expect("found");
                Described {
                    provider: r.2.as_bytes()[0],
                    deterministic: r.3,
                    encoding: r.4,
                    collate: r.5.map(String::from),
                    ctype: r.6.map(String::from),
                    locale: r.7.map(String::from),
                    version: r.9.map(String::from),
                    performed_as: String::from(name),
                }
            }
        })
    }

    fn exec_drop_collations(
        &mut self,
        names: &[String],
        if_exists: bool,
        cascade: bool,
    ) -> Result<QueryResult, EngineError> {
        let mut keys = Vec::new();
        for name in names {
            let found = self.find_collation(name);
            if let Ok(Some(found)) = &found {
                self.require_collation_owner(found, Some(name))?;
            }
            let missing = match found {
                Ok(Some(Found::User(key))) => {
                    keys.push(key);
                    continue;
                }
                Ok(Some(Found::Builtin(_, name))) => {
                    return Err(refused(format!(
                        "cannot drop collation {} because it is required by the database system",
                        crate::eval::strings::pg_quote_ident(name)
                    )));
                }
                Ok(None) => (
                    missing_message(name),
                    format!("collation \"{}\" does not exist", shown(name)),
                ),
                Err(schema_missing) => (schema_missing.clone(), schema_missing),
            };
            let (error, skipped) = missing;
            if !if_exists {
                return Err(refused(error));
            }
            self.notice(format!("{skipped}, skipping"));
        }
        for key in &keys {
            self.drop_collation_dependents(key, cascade)?;
            self.active_catalog_mut().drop_collation(key);
        }
        Ok(self.collation_done())
    }

    pub(crate) fn rename_collation(
        &mut self,
        name: &str,
        new_name: &str,
    ) -> Result<(), EngineError> {
        let key = self.user_collation(name)?;
        let schema = split_key(&key).0;
        let new_key = match key.rfind(SEP) {
            Some(i) => format!("{}{new_name}", &key[..=i]),
            None => String::from(new_name),
        };
        self.move_collation(&key, &new_key, new_name, schema)
    }

    fn set_collation_schema(&mut self, name: &str, schema: &str) -> Result<(), EngineError> {
        let key = self.user_collation(name)?;
        if !self.active_catalog().schema_exists(schema) {
            return Err(crate::schema_acl::schema_missing(schema));
        }
        let bare = bare_of(&key);
        let new_key = self.collation_key_in(schema, bare);
        if new_key == key {
            return Ok(());
        }
        self.move_collation(&key, &new_key, bare, schema)
    }

    fn move_collation(
        &mut self,
        key: &str,
        new_key: &str,
        bare: &str,
        schema: &str,
    ) -> Result<(), EngineError> {
        let taken = self.active_catalog().collation(new_key).map(|c| c.encoding);
        if let Some(encoding) = taken {
            return Err(refused(format!(
                "{} in schema \"{schema}\"",
                exists_message(bare, encoding)
            )));
        }
        self.active_catalog_mut().rekey_collation(key, new_key);
        Ok(())
    }

    pub(crate) fn set_collation_owner(
        &mut self,
        name: &str,
        role: &str,
    ) -> Result<(), EngineError> {
        let key = self.user_collation(name)?;
        if let Some(c) = self.active_catalog_mut().collation_mut(&key) {
            c.owner = Some(String::from(role));
        }
        Ok(())
    }

    /// How a message names collation `key`: bare when that finds it.
    pub(crate) fn collation_shown(&self, key: &str) -> String {
        let (schema, bare) = split_key(key);
        let quote = crate::eval::strings::pg_quote_ident;
        match self.find_collation(&quote(bare)) {
            Ok(Some(Found::User(k))) if k == key => quote(bare),
            _ => format!("{}.{}", quote(schema), quote(bare)),
        }
    }

    /// What a column declaring `COLLATE <written>` keeps: the name it is
    /// performed as, and the OID when it is a collation made here.
    pub(crate) fn bound_collation(&self, written: &str) -> (String, Option<u32>) {
        let found = match builtin(written) {
            Some(_) => None,
            None => self.find_collation(written).ok().flatten(),
        };
        match found {
            Some(Found::User(key)) => {
                let spec = self
                    .active_catalog()
                    .collation(&key)
                    .map(|c| c.performed_as.clone());
                (
                    spec.unwrap_or_else(|| String::from(written)),
                    self.collation_oid(&key),
                )
            }
            _ => (String::from(written), None),
        }
    }

    pub(crate) fn bind_column_collation(&self, c: &mut spg_storage::ColumnSchema) {
        if let Some(written) = c.collation_name.clone() {
            let (name, oid) = self.bound_collation(&written);
            (c.collation_name, c.collation_oid) = (Some(name), oid);
        }
    }

    /// Whether the collation `CREATE COLLATION` made with this OID is the
    /// one its bare name finds; `None` when there is none.
    pub(crate) fn collation_is_visible(&self, oid: u32) -> Option<bool> {
        let key = self
            .active_catalog()
            .object_for_oid(OidClass::Collation, oid)?;
        let bare = crate::eval::strings::pg_quote_ident(bare_of(key));
        let found = self.find_collation(bare.trim_matches('"')).ok().flatten();
        Some(matches!(found, Some(Found::User(k)) if k == key))
    }

    /// `'…'::regcollation`: the OID a written name resolves to, each part
    /// read by `ident` (quoted keeps its case, unquoted folds).
    pub(crate) fn regcollation_oid(
        &self,
        written: &str,
        ident: fn(&str) -> String,
    ) -> Result<i64, String> {
        let key: Vec<String> = qualified_parts(written).into_iter().map(ident).collect();
        match self.collation_named(&key.join(&String::from(SEP))) {
            Ok(Found::User(k)) => Ok(self.collation_oid(&k).map_or(0, i64::from)),
            Ok(Found::Builtin(oid, _)) => Ok(i64::from(oid)),
            Err(EngineError::Unsupported(m)) => Err(m),
            Err(other) => Err(other.to_string()),
        }
    }

    /// `oid::regcollation`: the name, qualified when the bare name would
    /// find another; `None` for an oid naming no collation.
    pub(crate) fn regcollation_name(&self, oid: i64) -> Option<String> {
        let oid = u32::try_from(oid).ok()?;
        match self
            .active_catalog()
            .object_for_oid(OidClass::Collation, oid)
        {
            Some(key) => Some(self.collation_shown(key)),
            None => PG_COLLATIONS
                .iter()
                .find(|r| r.0 == oid && builtin(r.1).is_some())
                .map(|r| crate::eval::strings::pg_quote_ident(r.1)),
        }
    }

    /// The collation's OID, for a column that declares it.
    pub(crate) fn collation_oid(&self, key: &str) -> Option<u32> {
        self.active_catalog().oid_of(OidClass::Collation, key)
    }

    pub(crate) fn collation_done(&self) -> QueryResult {
        QueryResult::CommandOk {
            affected: 0,
            modified_catalog: self.catalog_change_is_committed(),
        }
    }
}

/// A possibly schema-qualified name split at the dots outside quotes.
fn qualified_parts(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut start, mut quoted) = (0, false);
    for (i, ch) in s.char_indices() {
        match ch {
            '"' => quoted = !quoted,
            '.' if !quoted => {
                parts.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&s[start..]);
    parts
}
