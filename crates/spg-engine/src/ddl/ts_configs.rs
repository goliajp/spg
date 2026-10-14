//! `CREATE`, `ALTER` and `DROP TEXT SEARCH CONFIGURATION`. A configuration
//! maps token types to the dictionaries SPG performs; `to_tsvector` and the
//! rest read it by name through `fts::names`, set per statement.

use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use spg_sql::ast::{AlterObjectKind, Statement, TsMapping};
use spg_sql::namespace::{SEP, bare_of, qualified_key, split_key};
use spg_storage::{OidClass, TsConfigDef};

use super::builtin_objects::{FIRST_UNPINNED_OID, builtin, catalog_key, stored_map};
use super::conversions::written;
use super::owner_checks::{Owned, written as shown};
use crate::fts::{TokenType, TsConfig, TsDict, TsMap};
use crate::{Engine, EngineError, QueryResult};

fn refused(msg: String) -> EngineError {
    EngineError::Unsupported(msg)
}

fn missing(name: &str) -> String {
    format!(
        "text search configuration \"{}\" does not exist",
        shown(name)
    )
}

/// A configuration a name resolves to.
pub(crate) enum Found {
    /// One `CREATE TEXT SEARCH CONFIGURATION` made, by key.
    User(String),
    /// One of PostgreSQL's that SPG performs, by oid and name.
    Builtin(i64, &'static str),
}

type Map = Vec<(i32, Vec<String>)>;

/// What `def` performs: each dictionary a built-in one's name or the key of one made here.
pub(crate) fn performed(cat: &spg_storage::Catalog, def: &TsConfigDef) -> TsConfig {
    let entries = def.map.iter().filter_map(|(ty, dicts)| {
        let dicts = dicts
            .iter()
            .filter_map(|d| {
                TsDict::from_name(d)
                    .or_else(|| cat.ts_dict(d).map(|def| super::ts_dicts::made(cat, def)))
            })
            .collect();
        Some((TokenType::from_id(*ty)?, dicts))
    });
    TsConfig::Mapped(Arc::new(TsMap::new(entries)))
}

fn token_types(types: &[String]) -> Result<Vec<i32>, EngineError> {
    types
        .iter()
        .map(|t| {
            TokenType::from_alias(t)
                .map(|ty| ty as i32)
                .ok_or_else(|| refused(format!("token type \"{t}\" does not exist")))
        })
        .collect()
}

impl Engine {
    pub(crate) fn exec_ts_config_statement(
        &mut self,
        stmt: &Statement,
    ) -> Result<QueryResult, EngineError> {
        match stmt {
            Statement::CreateTsConfig { name, options } => {
                self.exec_create_ts_config(name, options)?
            }
            Statement::AlterTsMapping { name, action } => self.alter_ts_mapping(name, action)?,
            Statement::DropObjects {
                names,
                if_exists,
                cascade,
                ..
            } => self.exec_drop_ts_configs(names, *if_exists, *cascade)?,
            Statement::AlterObjectSetSchema {
                kind: AlterObjectKind::TsConfig,
                name,
                schema,
                ..
            } => self.set_ts_config_schema(name, schema)?,
            other => return Err(refused(format!("cannot perform {other}"))),
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: self.catalog_change_is_committed(),
        })
    }

    fn ts_config_key_in(&self, schema: &str, bare: &str) -> String {
        self.qualified_creation_key(&qualified_key(schema, bare))
    }

    /// The configuration `name` names: `pg_catalog`'s first, then in its written schema or the
    /// first on the search path holding one. `Err` names a written schema that does not exist.
    pub(crate) fn find_ts_config(&self, name: &str) -> Result<Option<Found>, String> {
        let cat = self.active_catalog();
        let (schema, bare) = written(name);
        // `pg_catalog` first: its built-ins, then those a superuser changed
        if schema.is_none_or(|s| s == "pg_catalog") {
            if let Some((oid, name)) = builtin(cat, bare) {
                return Ok(Some(Found::Builtin(oid, name)));
            }
            let key = catalog_key(bare);
            if cat.ts_config(&key).is_some() || schema.is_some() {
                return Ok(cat.ts_config(&key).is_some().then_some(Found::User(key)));
            }
        }
        if let Some(schema) = schema {
            if !cat.schema_exists(schema) {
                return Err(format!("schema \"{schema}\" does not exist"));
            }
            let key = self.ts_config_key_in(schema, bare);
            return Ok(cat.ts_config(&key).is_some().then_some(Found::User(key)));
        }
        Ok(self
            .search_path()
            .iter()
            .filter(|s| cat.schema_exists(s))
            .map(|s| self.ts_config_key_in(s, bare))
            .find(|k| cat.ts_config(k).is_some())
            .map(Found::User))
    }

    pub(crate) fn ts_config_named(&self, name: &str) -> Result<Found, EngineError> {
        self.find_ts_config(name)
            .map_err(refused)?
            .ok_or_else(|| refused(missing(name)))
    }

    fn exec_create_ts_config(
        &mut self,
        name: &str,
        options: &[(String, String)],
    ) -> Result<(), EngineError> {
        let key = match written(name) {
            (Some(schema), bare) => {
                if !self.active_catalog().schema_exists(schema) {
                    return Err(crate::schema_acl::schema_missing(schema));
                }
                self.ts_config_key_in(schema, bare)
            }
            (None, bare) => self.creation_key(bare, false)?,
        };
        let (mut parser, mut copy) = (None, None);
        for (option, value) in options {
            match option.as_str() {
                "parser" => parser = Some(value),
                "copy" => copy = Some(value),
                other => {
                    return Err(refused(format!(
                        "text search configuration parameter \"{other}\" not recognized"
                    )));
                }
            }
        }
        let map = match (parser, copy) {
            (Some(_), Some(_)) => {
                return Err(refused(String::from(
                    "cannot specify both PARSER and COPY options",
                )));
            }
            (None, None) => return Err(refused(String::from("text search parser is required"))),
            (Some(p), None) => {
                if !matches!(written(p), (None | Some("pg_catalog"), "default")) {
                    return Err(refused(format!(
                        "text search parser \"{}\" does not exist",
                        shown(p)
                    )));
                }
                Vec::new()
            }
            (None, Some(from)) => match self.ts_config_named(from)? {
                Found::User(k) => self
                    .active_catalog()
                    .ts_config(&k)
                    .expect("found")
                    .map
                    .clone(),
                Found::Builtin(_, n) => stored_map(&TsConfig::builtin(n).expect("built in")),
            },
        };
        let cat = self.active_catalog();
        if cat.ts_config(&key).is_some() {
            let namespace = crate::system_catalog::namespace_oid_for_relname(cat, &key);
            return Err(refused(format!(
                "duplicate key value violates unique constraint \"pg_ts_config_cfgname_index\"\n\
                 DETAIL:  Key (cfgname, cfgnamespace)=({}, {namespace}) already exists.",
                bare_of(&key)
            )));
        }
        let owner = Some(String::from(self.current_role()));
        self.active_catalog_mut()
            .create_ts_config(TsConfigDef { key, map, owner });
        Ok(())
    }

    fn alter_ts_mapping(&mut self, name: &str, action: &TsMapping) -> Result<(), EngineError> {
        let key = self.user_ts_config(name, true)?;
        let cat = self.active_catalog();
        let mut map = cat.ts_config(&key).expect("found").map.clone();
        let oid = cat.oid_of(OidClass::TsConfig, &key).unwrap_or(0);
        match action {
            TsMapping::Set { add, types, dicts } => {
                let types = token_types(types)?;
                let dicts: Vec<String> = dicts
                    .iter()
                    .map(|d| self.ts_config_dictionary(d))
                    .collect::<Result<_, _>>()?;
                for ty in types {
                    match map.binary_search_by_key(&ty, |e| e.0) {
                        Ok(_) if *add => {
                            return Err(refused(format!(
                                "duplicate key value violates unique constraint \
                                 \"pg_ts_config_map_index\"\nDETAIL:  Key (mapcfg, \
                                 maptokentype, mapseqno)=({oid}, {ty}, 1) already exists."
                            )));
                        }
                        Ok(i) => map[i].1.clone_from(&dicts),
                        Err(i) => map.insert(i, (ty, dicts.clone())),
                    }
                }
            }
            TsMapping::Replace { types, old, new } => {
                let types = types.as_deref().map(token_types).transpose()?;
                let (old, new) = (
                    self.ts_config_dictionary(old)?,
                    self.ts_config_dictionary(new)?,
                );
                for (ty, chain) in &mut map {
                    if types.as_ref().is_none_or(|t| t.contains(ty)) {
                        for d in chain.iter_mut().filter(|d| **d == old) {
                            d.clone_from(&new);
                        }
                    }
                }
            }
            TsMapping::Drop { if_exists, types } => {
                for (ty, alias) in token_types(types)?.into_iter().zip(types) {
                    match map.binary_search_by_key(&ty, |e| e.0) {
                        Ok(i) => {
                            map.remove(i);
                        }
                        Err(_) => {
                            let msg = format!("mapping for token type \"{alias}\" does not exist");
                            if !*if_exists {
                                return Err(refused(msg));
                            }
                            self.notice(format!("{msg}, skipping"));
                        }
                    }
                }
            }
        }
        self.active_catalog_mut().set_ts_config_map(&key, map);
        Ok(())
    }

    fn exec_drop_ts_configs(
        &mut self,
        names: &[String],
        if_exists: bool,
        cascade: bool,
    ) -> Result<(), EngineError> {
        let mut keys: Vec<String> = Vec::new();
        for name in names {
            let missing = match self.find_ts_config(name) {
                Ok(Some(found)) => {
                    let (key, oid) = match &found {
                        Found::User(key) => (Some(key.as_str()), self.ts_config_oid(key)),
                        Found::Builtin(oid, _) => (None, *oid),
                    };
                    self.require_written_owner(Owned::TsConfig, key, name)?;
                    if oid < FIRST_UNPINNED_OID {
                        let shown = match &found {
                            Found::User(key) => self.ts_config_shown(key),
                            Found::Builtin(_, n) => String::from(*n),
                        };
                        return Err(refused(format!(
                            "cannot drop text search configuration {shown} because it is \
                             required by the database system"
                        )));
                    }
                    // a built-in one is taken over first, and stays hidden
                    let key = self.user_ts_config(name, true)?;
                    keys.push(key);
                    continue;
                }
                Ok(None) => missing(name),
                Err(schema_missing) => schema_missing,
            };
            if !if_exists {
                return Err(refused(missing));
            }
            self.notice(format!("{missing}, skipping"));
        }
        for key in &keys {
            self.drop_ts_config_dependents(key, cascade)?;
        }
        for key in &keys {
            self.active_catalog_mut().drop_ts_config(key);
        }
        Ok(())
    }

    pub(crate) fn rename_ts_config(
        &mut self,
        name: &str,
        new_name: &str,
    ) -> Result<(), EngineError> {
        let key = self.user_ts_config(name, false)?;
        let schema = split_key(&key).0;
        let new_key = match key.rfind(SEP) {
            Some(i) => format!("{}{new_name}", &key[..=i]),
            None => String::from(new_name),
        };
        self.move_ts_config(&key, &new_key, new_name, schema)
    }

    fn set_ts_config_schema(&mut self, name: &str, schema: &str) -> Result<(), EngineError> {
        let key = self.user_ts_config(name, false)?;
        if !self.active_catalog().schema_exists(schema) {
            return Err(crate::schema_acl::schema_missing(schema));
        }
        let bare = bare_of(&key);
        let new_key = self.ts_config_key_in(schema, bare);
        if new_key == key {
            return Ok(());
        }
        self.move_ts_config(&key, &new_key, bare, schema)
    }

    fn move_ts_config(
        &mut self,
        key: &str,
        new_key: &str,
        bare: &str,
        schema: &str,
    ) -> Result<(), EngineError> {
        if !self.active_catalog_mut().rekey_ts_config(key, new_key) {
            return Err(refused(format!(
                "text search configuration \"{bare}\" already exists in schema \"{schema}\""
            )));
        }
        Ok(())
    }

    pub(crate) fn set_ts_config_owner(
        &mut self,
        name: &str,
        role: &str,
    ) -> Result<(), EngineError> {
        let key = self.user_ts_config(name, false)?;
        self.active_catalog_mut().set_ts_config_owner(&key, role);
        Ok(())
    }
}
