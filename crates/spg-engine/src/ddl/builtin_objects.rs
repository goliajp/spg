//! Built-in objects a superuser changes: taking one over as an object like
//! one CREATE made, which a name then reaches instead; and the pinned ones,
//! which may be changed but never dropped.

use alloc::format;
use alloc::string::String;

use spg_sql::namespace::SEP;
use spg_storage::{ConversionDef, OidClass, TsConfigDef};

use super::conversions::Found as ConversionFound;
use super::owner_checks::{Owned, written};
use super::ts_configs::Found;
use crate::fts::{TokenType, TsConfig};
use crate::{Engine, EngineError};

type Map = alloc::vec::Vec<(i32, alloc::vec::Vec<String>)>;

/// A configuration's mapping as stored: its dictionaries by name.
pub(super) fn stored_map(config: &TsConfig) -> Map {
    TokenType::ALL
        .into_iter()
        .map(|ty| (ty as i32, config.chain(ty)))
        .filter(|(_, chain)| !chain.is_empty())
        .map(|(ty, chain)| (ty, chain.iter().map(|d| String::from(d.name())).collect()))
        .collect()
}

/// A built-in configuration by name, unless a superuser took it over or
/// dropped it.
pub(crate) fn builtin(cat: &spg_storage::Catalog, bare: &str) -> Option<(i64, &'static str)> {
    let found = if bare == "simple" {
        Some((TsConfig::SIMPLE_OID, "simple"))
    } else {
        TsConfig::BUILTIN
            .iter()
            .find(|(_, n, _)| *n == bare)
            .map(|(oid, n, _)| (*oid, *n))
    };
    found.filter(|(oid, _)| {
        !cat.builtin_hidden(OidClass::TsConfig, u32::try_from(*oid).unwrap_or(0))
    })
}

/// The key a built-in taken over is filed under: `pg_catalog`'s, written
/// out (a relation key leaves `pg_catalog` implicit).
pub(super) fn catalog_key(bare: &str) -> String {
    format!("pg_catalog{SEP}{bare}")
}

/// Below this, a built-in object is pinned: it may be changed, never dropped.
pub(super) const FIRST_UNPINNED_OID: i64 = 12_000;

impl Engine {
    /// The configuration `ALTER` changes, once the current role may act as
    /// its owner (named `as_written`, or bare): a built-in one is first
    /// taken over, under its own OID, as one made here.
    pub(super) fn user_ts_config(
        &mut self,
        name: &str,
        as_written: bool,
    ) -> Result<String, EngineError> {
        let found = self.ts_config_named(name)?;
        let (key, bare) = match &found {
            Found::User(key) => (Some(key.as_str()), spg_sql::namespace::bare_of(key)),
            Found::Builtin(_, n) => (None, *n),
        };
        let shown = if as_written {
            written(name)
        } else {
            String::from(bare)
        };
        self.require_key_owner(Owned::TsConfig, key, || {
            format!("text search configuration {shown}")
        })?;
        match found {
            Found::User(key) => Ok(key),
            Found::Builtin(oid, name) => {
                let key = catalog_key(name);
                let map = stored_map(&TsConfig::builtin(name).expect("built in"));
                let def = TsConfigDef {
                    key: key.clone(),
                    map,
                    owner: None,
                };
                let cat = self.active_catalog_mut();
                cat.create_ts_config(def);
                cat.hide_builtin(
                    OidClass::TsConfig,
                    u32::try_from(oid).unwrap_or(0),
                    Some(&key),
                );
                Ok(key)
            }
        }
    }

    /// The conversion `ALTER` changes, once the current role may act as its
    /// owner: a built-in one is first taken over, under its own OID, as one
    /// made here.
    pub(super) fn user_conversion(&mut self, name: &str) -> Result<String, EngineError> {
        let found = self.conversion_named(name)?;
        let (key, bare) = match &found {
            ConversionFound::User(key) => (Some(key.as_str()), spg_sql::namespace::bare_of(key)),
            ConversionFound::Builtin(_, n) => (None, *n),
        };
        self.require_key_owner(Owned::Conversion, key, || format!("conversion {bare}"))?;
        match found {
            ConversionFound::User(key) => Ok(key),
            ConversionFound::Builtin(oid, name) => {
                let c = crate::system_catalog::builtin_conversion(self.active_catalog(), name)
                    .expect("built in");
                let key = catalog_key(name);
                let def = ConversionDef {
                    key: key.clone(),
                    source: c.2.into(),
                    destination: c.3.into(),
                    function: c.5.into(),
                    is_default: c.6,
                    owner: None,
                };
                let cat = self.active_catalog_mut();
                cat.create_conversion(def);
                cat.hide_builtin(
                    OidClass::Conversion,
                    u32::try_from(oid).unwrap_or(0),
                    Some(&key),
                );
                Ok(key)
            }
        }
    }

    /// PostgreSQL's refusal for a pinned object among those `DROP SCHEMA`
    /// lists, by their marked keys.
    pub(super) fn pinned_among(&self, listed: &[(String, String)]) -> Option<EngineError> {
        use super::drop_schema::{COLLATION_MARK, CONVERSION_MARK, TS_CONFIG_MARK};
        let cat = self.active_catalog();
        listed.iter().find_map(|(marked, shown)| {
            let (kind, class, key) = [
                ("conversion", OidClass::Conversion, CONVERSION_MARK),
                ("collation", OidClass::Collation, COLLATION_MARK),
                (
                    "text search configuration",
                    OidClass::TsConfig,
                    TS_CONFIG_MARK,
                ),
            ]
            .into_iter()
            .find_map(|(kind, class, mark)| Some((kind, class, marked.strip_prefix(mark)?)))?;
            let oid = cat.oid_of(class, key)?;
            (i64::from(oid) < FIRST_UNPINNED_OID).then(|| {
                EngineError::Unsupported(format!(
                    "cannot drop {kind} {shown} because it is required by the database system"
                ))
            })
        })
    }
}
