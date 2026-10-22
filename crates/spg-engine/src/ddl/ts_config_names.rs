//! The names a text search configuration goes by: `regconfig` input and
//! output, `SET default_text_search_config`, the names a statement can
//! use, and how a sentence shows one.

use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use spg_sql::namespace::{SEP, bare_of, display_key, schema_of, split_key};
use spg_storage::OidClass;

use super::ts_configs::{Found, performed};
use crate::fts::TsConfig;
use crate::{Engine, EngineError};

impl Engine {
    /// How a configuration is named in a sentence: bare when the bare name
    /// finds it, else with its schema.
    pub(crate) fn ts_config_shown(&self, key: &str) -> String {
        let (schema, bare) = split_key(key);
        let quote = crate::eval::strings::pg_quote_ident;
        match self.find_ts_config(bare) {
            Ok(Some(Found::User(k))) if k == key => quote(bare),
            _ => format!("{}.{}", quote(schema), quote(bare)),
        }
    }

    /// `'name'::regconfig`: the oid, or PostgreSQL's error.
    pub(crate) fn regconfig_oid(&self, text: &str) -> Result<i64, String> {
        let (schema, bare) = crate::fts::split_name(text)
            .ok_or_else(|| format!("improper qualified name (too many dotted names): {text}"))?;
        let name = match schema {
            Some(s) => format!("{s}{SEP}{bare}"),
            None => bare,
        };
        match self.find_ts_config(&name) {
            Ok(Some(Found::User(k))) => Ok(self.ts_config_oid(&k)),
            Ok(Some(Found::Builtin(oid, _))) => Ok(oid),
            Ok(None) | Err(_) => Err(format!(
                "text search configuration \"{}\" does not exist",
                text.trim()
            )),
        }
    }

    /// `oid::regconfig`: the name, qualified when the bare name would find
    /// another; `None` for an oid naming no configuration.
    pub(crate) fn regconfig_name(&self, oid: i64) -> Option<String> {
        let found = u32::try_from(oid)
            .ok()
            .and_then(|o| self.active_catalog().object_for_oid(OidClass::TsConfig, o));
        match found {
            Some(key) => Some(self.ts_config_shown(key)),
            None if oid == TsConfig::SIMPLE_OID => Some(String::from("simple")),
            None => TsConfig::BUILTIN
                .iter()
                .find(|(o, ..)| *o == oid)
                .map(|(_, n, _)| String::from(*n)),
        }
    }

    pub(crate) fn ts_config_oid(&self, key: &str) -> i64 {
        self.active_catalog()
            .oid_of(OidClass::TsConfig, key)
            .map_or(0, i64::from)
    }

    /// `SET default_text_search_config`: the configuration's qualified
    /// name, as PostgreSQL stores it.
    pub(crate) fn canonical_ts_config(&self, value: &str) -> Result<String, EngineError> {
        let invalid = || {
            EngineError::Unsupported(format!(
                "invalid value for parameter \"default_text_search_config\": \"{value}\""
            ))
        };
        let oid = self.regconfig_oid(value).map_err(|_| invalid())?;
        match u32::try_from(oid)
            .ok()
            .and_then(|o| self.active_catalog().object_for_oid(OidClass::TsConfig, o))
        {
            Some(key) => Ok(format!("{}.{}", schema_of(key), bare_of(key))),
            None => Ok(format!(
                "pg_catalog.{}",
                self.regconfig_name(oid).ok_or_else(invalid)?
            )),
        }
    }

    /// The configurations in `schema`, oldest first, marked for `DROP
    /// SCHEMA`'s listing.
    pub(crate) fn ts_configs_in_schema(&self, schema: &str) -> Vec<(String, String)> {
        let cat = self.active_catalog();
        let mut keys: Vec<&str> = cat
            .ts_configs()
            .filter(|c| {
                spg_sql::namespace::is_qualified(&c.key) && cat.in_schema_here(&c.key, schema)
            })
            .map(|c| c.key.as_str())
            .collect();
        keys.sort_by_key(|k| cat.oid_of(OidClass::TsConfig, k));
        keys.into_iter()
            .map(|k| {
                (
                    format!("{}{k}", super::drop_schema::TS_CONFIG_MARK),
                    display_key(k),
                )
            })
            .collect()
    }

    /// The names this statement can give a configuration made here.
    fn statement_ts_config_names(&self) -> crate::fts::names::Names {
        let cat = self.active_catalog();
        let mut names = crate::fts::names::Names::default();
        let builtins = [(TsConfig::SIMPLE_OID, "simple")]
            .into_iter()
            .chain(TsConfig::BUILTIN.iter().map(|(o, n, _)| (*o, *n)));
        for (oid, name) in builtins {
            let oid = u32::try_from(oid).unwrap_or(0);
            if cat.builtin_hidden(spg_storage::OidClass::TsConfig, oid) {
                names.hidden.push(name);
            }
        }
        for def in cat.ts_configs() {
            let (schema, bare) = split_key(&def.key);
            let map = match performed(cat, def) {
                TsConfig::Mapped(map) => map,
                _ => unreachable!("a stored configuration is mapped"),
            };
            names.qualified.push((schema.into(), bare.into(), map));
        }
        for def in cat.ts_dicts() {
            let (schema, bare) = split_key(&def.key);
            let dict = super::ts_dicts::made(cat, def);
            names.dicts.push((schema.into(), bare.into(), dict));
            let oid = cat
                .oid_of(spg_storage::OidClass::TsDict, &def.key)
                .unwrap_or(0);
            names.dict_names.push((oid, self.ts_dict_shown(&def.key)));
        }
        let path = self.search_path();
        for schema in core::iter::once("pg_catalog").chain(path.iter().map(String::as_str)) {
            for (s, bare, map) in &names.qualified {
                if *s == schema && !names.visible.iter().any(|(b, _)| b == bare) {
                    names.visible.push((bare.clone(), Arc::clone(map)));
                }
            }
            for (s, bare, dict) in &names.dicts {
                if *s == schema && !names.visible_dicts.iter().any(|(b, _)| b == bare) {
                    names.visible_dicts.push((bare.clone(), *dict));
                }
            }
        }
        names
    }

    /// Set, for this thread, the names this statement can give a collation
    /// or a text search configuration made here, and the session's search
    /// path: a pooled thread last served whichever session ran on it.
    pub(crate) fn install_statement_names(&self) {
        #[cfg(feature = "std")]
        spg_storage::name_context::install_for_thread(Some(self.usable_names()));
        crate::collate::names::install(self.statement_collation_names());
        crate::fts::names::install(self.statement_ts_config_names());
        crate::aggregate::user::install(self.active_catalog());
        crate::row_typeof::clear();
        crate::reg_names::install(self);
    }
}
