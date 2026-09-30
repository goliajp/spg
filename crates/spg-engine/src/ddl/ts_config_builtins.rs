//! Built-in text search configurations: which a name still reaches, and
//! taking one over when a superuser changes it.

use alloc::format;
use alloc::string::String;

use spg_sql::namespace::SEP;
use spg_storage::{OidClass, TsConfigDef};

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
    /// The configuration `ALTER` changes: a built-in one is first taken
    /// over, under its own OID, as one made here.
    pub(super) fn user_ts_config(&mut self, name: &str) -> Result<String, EngineError> {
        match self.ts_config_named(name)? {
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
}
