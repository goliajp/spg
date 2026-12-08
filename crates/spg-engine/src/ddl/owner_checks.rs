//! Who may change an object: a role that may act as its owner, as on
//! PostgreSQL, named as PostgreSQL's message for that statement names it.

use alloc::format;
use alloc::string::String;

use spg_sql::ast::AlterObjectKind;
use spg_sql::namespace::{bare_of, schema_of};
use spg_storage::NonTableKind;

use crate::{Engine, EngineError};

/// A catalog object whose owner its definition records, by key.
#[derive(Clone, Copy)]
pub(crate) enum Owned {
    Conversion,
    Collation,
    TsConfig,
    Aggregate,
}

/// A name as written, with its schema when one was.
pub(crate) fn written(name: &str) -> String {
    name.replace(spg_sql::namespace::SEP, ".")
}

/// The owner an enum, composite or domain type filed under `key` records.
pub(crate) fn type_owner<'a>(cat: &'a spg_storage::Catalog, key: &str) -> Option<&'a str> {
    [
        NonTableKind::EnumType,
        NonTableKind::CompositeType,
        NonTableKind::DomainType,
    ]
    .into_iter()
    .find_map(|k| cat.object_owner(k, key))
}

impl Engine {
    /// `ALTER <kind> … RENAME TO | OWNER TO | SET SCHEMA` by the owner: `Ok(Some(schema))`.
    pub(crate) fn require_alter_owner(
        &self,
        kind: AlterObjectKind,
        name: &str,
        args: Option<&[String]>,
    ) -> Result<Option<String>, EngineError> {
        use AlterObjectKind as K;
        use NonTableKind as N;
        let cat = self.active_catalog();
        let catalog = || String::from("pg_catalog");
        let (owner, what, schema) = match kind {
            K::Database => unreachable!("a database's owner is checked by alter_database_owner"),
            K::View => {
                let Some(v) = cat.view(name) else {
                    return Ok(None);
                };
                let owner = cat.object_owner(N::View, &v.name);
                (
                    owner,
                    format!("view {}", bare_of(&v.name)),
                    String::from(schema_of(&v.name)),
                )
            }
            K::MaterializedView => {
                let Some(t) = cat
                    .get(name)
                    .filter(|t| cat.materialized_views().contains_key(&t.schema().name))
                else {
                    return Ok(None);
                };
                let owner = t.schema().owner.as_deref();
                (
                    owner,
                    format!("materialized view {}", bare_of(name)),
                    String::from(schema_of(name)),
                )
            }
            K::Sequence => {
                let key = cat.path_key(name).unwrap_or_else(|| String::from(name));
                let Some(def) = cat.sequences_all().get(&key) else {
                    return Ok(None);
                };
                let owner = crate::system_catalog::sequence_owner(cat, def);
                (
                    owner,
                    format!("sequence {}", bare_of(&key)),
                    String::from(schema_of(&key)),
                )
            }
            K::Type => {
                let Some(key) = cat.user_type_key(name) else {
                    return Ok(None);
                };
                (
                    type_owner(cat, &key),
                    format!("type {}", written(name)),
                    String::from(schema_of(&key)),
                )
            }
            K::Function => {
                let Ok(Some(key)) = self.routine_key(name, args) else {
                    return Ok(None);
                };
                let Some(f) = cat.functions().get(&key) else {
                    return Ok(None);
                };
                let what = format!("function {}", bare_of(name));
                (f.owner.as_deref(), what, String::from(schema_of(&f.name)))
            }
            K::Aggregate => {
                let types = args.unwrap_or_default();
                let found = self.aggregate_key(name, types).ok().flatten();
                let what = format!("function {}", bare_of(name));
                match found.as_deref().and_then(|k| cat.aggregate(k)) {
                    Some(a) => (a.owner.as_deref(), what, String::from(schema_of(&a.name))),
                    None if crate::aggregate::is_builtin_aggregate_name(bare_of(name)) => {
                        return self.require_owner(None, || what).map(|()| Some(catalog()));
                    }
                    None => return Ok(None),
                }
            }
            K::Conversion => match self.conversion_named(name) {
                Ok(super::conversions::Found::User(k)) => {
                    let owner = cat.conversion(&k).and_then(|d| d.owner.as_deref());
                    (
                        owner,
                        format!("conversion {}", bare_of(&k)),
                        String::from(schema_of(&k)),
                    )
                }
                Ok(super::conversions::Found::Builtin(_, n)) => {
                    return self
                        .require_owner(None, || format!("conversion {n}"))
                        .map(|()| Some(catalog()));
                }
                Err(_) => return Ok(None),
            },
            K::Collation => match self.collation_named(name) {
                Ok(super::collations::Found::User(k)) => {
                    let owner = cat.collation(&k).and_then(|d| d.owner.as_deref());
                    (
                        owner,
                        format!("collation {}", bare_of(&k)),
                        String::from(schema_of(&k)),
                    )
                }
                Ok(super::collations::Found::Builtin(_, n)) => {
                    return self
                        .require_owner(None, || format!("collation {n}"))
                        .map(|()| Some(catalog()));
                }
                Err(_) => return Ok(None),
            },
            K::TsConfig => match self.ts_config_named(name) {
                Ok(super::ts_configs::Found::User(k)) => {
                    let owner = cat.ts_config(&k).and_then(|d| d.owner.as_deref());
                    let what = format!("text search configuration {}", bare_of(&k));
                    (owner, what, String::from(schema_of(&k)))
                }
                Ok(super::ts_configs::Found::Builtin(_, n)) => {
                    let what = format!("text search configuration {n}");
                    return self.require_owner(None, || what).map(|()| Some(catalog()));
                }
                Err(_) => return Ok(None),
            },
            K::TsDict => return self.require_ts_dict_owner(name),
            K::Schema => return Ok(None),
            K::Statistics => return self.require_statistics_alter(name),
            K::Publication => return self.require_publication_owner(name).map(|()| None),
            K::LargeObject | K::Subscription => return Ok(None),
        };
        self.require_owner(owner, || what).map(|()| Some(schema))
    }

    /// Refuse unless the current role may act as the owner of the object under `key` (none: a built-in).
    pub(crate) fn require_key_owner(
        &self,
        owned: Owned,
        key: Option<&str>,
        what: impl FnOnce() -> String,
    ) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let owner = key.and_then(|key| match owned {
            Owned::Conversion => cat.conversion(key).and_then(|d| d.owner.as_deref()),
            Owned::Collation => cat.collation(key).and_then(|d| d.owner.as_deref()),
            Owned::TsConfig => cat.ts_config(key).and_then(|d| d.owner.as_deref()),
            Owned::Aggregate => cat.aggregate(key).and_then(|d| d.owner.as_deref()),
        });
        self.require_owner(owner, what)
    }

    /// [`Self::require_key_owner`], naming the object as written, as `DROP` and `COMMENT ON` do.
    pub(crate) fn require_written_owner(
        &self,
        owned: Owned,
        key: Option<&str>,
        name: &str,
    ) -> Result<(), EngineError> {
        let word = match owned {
            Owned::Conversion => "conversion",
            Owned::Collation => "collation",
            Owned::TsConfig => "text search configuration",
            Owned::Aggregate => "aggregate",
        };
        self.require_key_owner(owned, key, || format!("{word} {}", written(name)))
    }

    /// The collation `found` names, named bare as `ALTER` does or as written.
    pub(super) fn require_collation_owner(
        &self,
        found: &super::collations::Found,
        written: Option<&str>,
    ) -> Result<(), EngineError> {
        use super::collations::Found;
        let (key, bare) = match found {
            Found::User(key) => (Some(key.as_str()), bare_of(key)),
            Found::Builtin(_, n) => (None, *n),
        };
        match written {
            Some(name) => self.require_written_owner(Owned::Collation, key, name),
            None => self.require_key_owner(Owned::Collation, key, || format!("collation {bare}")),
        }
    }

    /// The function filed under `key`, named `what`.
    pub(crate) fn require_function_owner(
        &self,
        key: &str,
        what: impl FnOnce() -> String,
    ) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let owner = cat.functions().get(key).and_then(|f| f.owner.as_deref());
        self.require_owner(owner, what)
    }

    /// `COMMENT ON <kind> <name>`, named as written; a missing object is left
    /// to the statement's own error, relations checked where they resolve.
    pub(crate) fn require_comment_owner(
        &self,
        kind: &str,
        name: &str,
        args: Option<&[String]>,
    ) -> Result<(), EngineError> {
        use super::{conversions, ts_configs};
        let cat = self.active_catalog();
        match kind {
            "conversion" => match self.conversion_named(name) {
                Ok(conversions::Found::User(k)) => {
                    self.require_written_owner(Owned::Conversion, Some(&k), name)
                }
                Ok(conversions::Found::Builtin(..)) => {
                    self.require_written_owner(Owned::Conversion, None, name)
                }
                Err(_) => Ok(()),
            },
            "collation" => match self.collation_named(name) {
                Ok(found) => self.require_collation_owner(&found, Some(name)),
                Err(_) => Ok(()),
            },
            "text search configuration" => match self.ts_config_named(name) {
                Ok(ts_configs::Found::User(k)) => {
                    self.require_written_owner(Owned::TsConfig, Some(&k), name)
                }
                Ok(ts_configs::Found::Builtin(..)) => {
                    self.require_written_owner(Owned::TsConfig, None, name)
                }
                Err(_) => Ok(()),
            },
            "aggregate" => match self.aggregate_key(name, args.unwrap_or_default()) {
                Ok(Some(k)) => self.require_written_owner(Owned::Aggregate, Some(&k), name),
                _ => Ok(()),
            },
            "function" => match self.routine_key(name, args) {
                Ok(Some(k)) => {
                    self.require_function_owner(&k, || format!("function {}", written(name)))
                }
                Ok(None) if crate::system_catalog::is_builtin_function(name, args) => {
                    self.require_owner(None, || format!("function {}", written(name)))
                }
                _ => Ok(()),
            },
            "type" | "domain" => match cat.user_type_key(name) {
                Some(key) => self.require_type_owner(&key, name),
                None => Ok(()),
            },
            "schema" if cat.schema_exists(name) => self.require_schema_owner(name),
            _ => Ok(()),
        }
    }

    /// The type filed under `key`, named as the statement wrote it; no type
    /// there is left to the statement's own error.
    pub(crate) fn require_type_owner(&self, key: &str, name: &str) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let exists = cat.enum_types().contains_key(key)
            || cat.composite_types().contains_key(key)
            || cat.domain_types().contains_key(key);
        if !exists {
            return Ok(());
        }
        let owner = type_owner(cat, key);
        self.require_owner(owner, || format!("type {}", written(name)))
    }

    /// `ALTER {VIEW|MATERIALIZED VIEW|FUNCTION} …` SPG does not perform: by the owner.
    pub(crate) fn exec_alter_object_other(
        &mut self,
        kind: AlterObjectKind,
        (name, args): (&str, Option<&[String]>),
        if_exists: bool,
        actions: &[spg_sql::ast::RoutineAction],
    ) -> Result<crate::QueryResult, EngineError> {
        let done = crate::QueryResult::CommandOk {
            affected: 0,
            modified_catalog: false,
        };
        if let AlterObjectKind::Function = kind {
            let key = self
                .routine_key(name, args)?
                .ok_or_else(|| crate::drop_routine::function_missing(name, args))?;
            self.require_function_owner(&key, || format!("function {}", written(name)))?;
            return self.alter_routine(&key, actions);
        }
        let cat = self.active_catalog();
        let exists = match kind {
            AlterObjectKind::View => cat.view(name).is_some(),
            _ => cat.materialized_views().contains_key(name),
        };
        if !exists {
            if if_exists {
                self.notice(format!(
                    "relation \"{}\" does not exist, skipping",
                    written(name)
                ));
                return Ok(done);
            }
            return Err(EngineError::Storage(
                spg_storage::StorageError::TableNotFound {
                    name: String::from(name),
                },
            ));
        }
        self.require_alter_owner(kind, name, None)?;
        Ok(done)
    }
}
