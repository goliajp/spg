//! `COMMENT ON`: the object a comment is on, found once, when it is made.
//!
//! The object must exist (PostgreSQL errors otherwise); `IS NULL` removes
//! the comment. What is stored is the object's identity, not its name
//! (see `spg_storage::comments`), so a rename keeps the comment and a new
//! object under an old name does not inherit one.

use alloc::string::String;

use spg_storage::{
    Catalog, CommentTarget, OidClass, PG_CLASS, PG_COLLATION, PG_CONVERSION, PG_NAMESPACE, PG_PROC,
    PG_TS_CONFIG, PG_TYPE, StorageError,
};

use crate::ddl::collations::Found as CollationFound;
use crate::ddl::conversions::Found;
use crate::ddl::ts_configs::Found as TsConfigFound;
use crate::{Engine, EngineError, QueryResult};

mod members;
pub(crate) use members::commented_relation;

fn relation_missing(name: &str) -> EngineError {
    EngineError::Storage(StorageError::TableNotFound { name: name.into() })
}

/// The `pg_class` OID of relation `name` (a key or a written name).
fn relation_oid(cat: &Catalog, name: &str) -> Option<u32> {
    crate::system_catalog::relation_oid(cat, &cat.in_this_database(name))
        .or_else(|| crate::eval::regclass_name_to_oid(cat, name))
        .and_then(|o| u32::try_from(o).ok())
}

/// A type's `pg_type` OID: one made here, or a built-in one.
fn type_oid(cat: &Catalog, name: &str) -> Option<u32> {
    cat.user_type_key(name)
        .and_then(|k| cat.oid_of(OidClass::Type, &k))
        .or_else(|| {
            crate::conversions::regtype_name_to_oid(&name.to_ascii_lowercase())
                .and_then(|o| u32::try_from(o).ok())
        })
}

fn schema_oid(cat: &Catalog, name: &str) -> Option<u32> {
    crate::system_catalog::builtin_schema_oid(name)
        .and_then(|o| u32::try_from(o).ok())
        .or_else(|| cat.schema_oid(name))
}

impl Engine {
    pub(crate) fn exec_comment_on(
        &mut self,
        kind: &str,
        name: &str,
        args: Option<&[String]>,
        comment: Option<&str>,
    ) -> Result<QueryResult, EngineError> {
        self.require_comment_owner(kind, name, args)?;
        // an empty comment is none; a built-in's own, removed, leaves an empty one to hide it
        if let Some((target, builtin)) = self.comment_target(kind, name, args)? {
            let described = match &target {
                CommentTarget::Object { class, oid } => {
                    crate::system_catalog::has_builtin_description(*class, *oid)
                }
                CommentTarget::Database { name } => {
                    crate::shared_comments::builtin_database_description(name).is_some()
                }
                CommentTarget::Column { .. } | CommentTarget::LargeObject { .. } => false,
            };
            let comment = if builtin || described {
                comment.or(Some(""))
            } else {
                comment
            };
            self.active_catalog_mut().set_comment(target, comment);
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: self.catalog_change_is_committed(),
        })
    }

    /// What `COMMENT ON <kind> <name>` is on, and whether it is a built-in with a comment
    /// of its own; `None` for a kind SPG does not hold comments for.
    pub(crate) fn comment_target(
        &self,
        kind: &str,
        name: &str,
        args: Option<&[String]>,
    ) -> Result<Option<(CommentTarget, bool)>, EngineError> {
        if kind == "conversion" {
            let cat = self.active_catalog();
            let (oid, builtin) = match self.conversion_named(name)? {
                Found::User(key) => (cat.oid_of(OidClass::Conversion, &key).unwrap_or(0), false),
                Found::Builtin(oid, _) => (u32::try_from(oid).unwrap_or(0), true),
            };
            let class = PG_CONVERSION;
            return Ok(Some((CommentTarget::Object { class, oid }, builtin)));
        }
        if kind == "language" {
            let oid = crate::languages::language_oid(name)?;
            let class = crate::languages::PG_LANGUAGE;
            return Ok(Some((CommentTarget::Object { class, oid }, false)));
        }
        if kind == "collation" {
            let oid = match self.collation_named(name)? {
                CollationFound::User(key) => self.collation_oid(&key).unwrap_or(0),
                CollationFound::Builtin(oid, _) => oid,
            };
            let class = PG_COLLATION;
            return Ok(Some((CommentTarget::Object { class, oid }, false)));
        }
        if kind == "aggregate" {
            let types = args.unwrap_or_default();
            let key = self.aggregate_key(name, types)?.ok_or_else(|| {
                EngineError::Unsupported(alloc::format!(
                    "aggregate {}({}) does not exist",
                    spg_sql::namespace::display_key(name),
                    crate::ddl::aggregates::shown_args(types)
                ))
            })?;
            let oid = self
                .active_catalog()
                .oid_of(OidClass::Function, &key)
                .unwrap_or(0);
            let class = PG_PROC;
            return Ok(Some((CommentTarget::Object { class, oid }, false)));
        }
        if kind == "text search configuration" {
            let oid = match self.ts_config_named(name)? {
                TsConfigFound::User(key) => self.ts_config_oid(&key),
                TsConfigFound::Builtin(oid, _) => oid,
            };
            let (class, oid) = (PG_TS_CONFIG, u32::try_from(oid).unwrap_or(0));
            return Ok(Some((CommentTarget::Object { class, oid }, false)));
        }
        let builtin = kind == "schema" && matches!(name, "public" | "pg_catalog");
        Ok(self
            .object_comment_target(kind, name, args)?
            .map(|t| (t, builtin)))
    }

    fn object_comment_target(
        &self,
        kind: &str,
        name: &str,
        args: Option<&[String]>,
    ) -> Result<Option<CommentTarget>, EngineError> {
        let cat = self.active_catalog();
        let object = |class, oid| Some(CommentTarget::Object { class, oid });
        Ok(match kind {
            "table" | "view" | "materialized" | "sequence" => {
                // 8.0.3 — a view is not in the table list
                let there = match kind {
                    "view" => cat.has_view(name),
                    "sequence" => cat.has_sequence(name),
                    _ => cat.get(name).is_some(),
                };
                let oid = there.then(|| relation_oid(cat, name)).flatten();
                object(PG_CLASS, oid.ok_or_else(|| relation_missing(name))?)
            }
            // 9.0.2 (C9) — by the index's own schema
            "index" => {
                let oid = crate::system_catalog::index_for_key(cat, name)
                    .and_then(|ci| u32::try_from(ci.oid).ok());
                object(PG_CLASS, oid.ok_or_else(|| relation_missing(name))?)
            }
            "column" => {
                let (tbl, col) = name.rsplit_once('.').ok_or_else(|| {
                    EngineError::Unsupported(alloc::format!("column \"{name}\" does not exist"))
                })?;
                let t = cat.get(tbl).ok_or_else(|| relation_missing(tbl))?;
                let column = t
                    .schema()
                    .columns
                    .iter()
                    .find(|c| c.name.eq_ignore_ascii_case(col))
                    .ok_or_else(|| {
                        EngineError::Unsupported(alloc::format!(
                            "column \"{col}\" of relation \"{}\" does not exist",
                            spg_sql::namespace::relname(tbl)
                        ))
                    })?;
                let table = relation_oid(cat, tbl).ok_or_else(|| relation_missing(tbl))?;
                Some(CommentTarget::Column {
                    table,
                    column: column.name.clone(),
                })
            }
            "type" | "domain" => {
                self.check_type_exists(name, kind == "domain")?;
                let oid = type_oid(cat, name).ok_or_else(|| {
                    EngineError::Unsupported(alloc::format!("type \"{name}\" does not exist"))
                })?;
                object(PG_TYPE, oid)
            }
            "function" => {
                let oid = match self.routine_key(name, args)? {
                    Some(key) => crate::system_catalog::function_oid_of_key(cat, &key),
                    None => {
                        crate::system_catalog::builtin_function(name, args)?
                            .ok_or_else(|| crate::drop_routine::function_missing(name, args))?
                            .0
                    }
                };
                object(PG_PROC, u32::try_from(oid).unwrap_or(0))
            }
            "schema" => {
                let oid =
                    schema_oid(cat, name).ok_or_else(|| crate::schema_acl::schema_missing(name))?;
                object(PG_NAMESPACE, oid)
            }
            "large object" => Some(self.large_object_comment_target(name)?),
            // one database under every name it answers to; held by name
            "database" => Some(CommentTarget::Database {
                name: String::from(name),
            }),
            "role" => Some(self.role_comment_target(name)?),
            _ => self.member_comment_target(kind, name, args)?,
        })
    }
}

/// Where a comment's `pg_description` row points; a database's is in `pg_shdescription`.
pub(crate) fn description_row(cat: &Catalog, target: &CommentTarget) -> Option<(u32, u32, i32)> {
    match target {
        // a dropped object's comments went with its OID (`prune_comments`)
        CommentTarget::Object { class, oid } => Some((*oid, *class, 0)),
        CommentTarget::Column { table, column } => {
            let Some(key) = cat.object_for_oid(OidClass::Table, *table) else {
                let attnum =
                    crate::ddl::alter_privileges::system_relations::attnum(cat, *table, column)?;
                return Some((*table, PG_CLASS, attnum));
            };
            let schema = cat.get_by_key(key)?.schema();
            let at = schema.columns.iter().position(|c| c.name == *column)?;
            Some((*table, PG_CLASS, i32::from(schema.attnum_of(at))))
        }
        CommentTarget::Database { .. } => None,
        CommentTarget::LargeObject { oid, .. } => (*target == cat.large_object_comment(*oid))
            .then_some((*oid, spg_storage::PG_LARGEOBJECT, 0)),
    }
}

/// Re-key the comments an image before FILE_VERSION 110 held by `"<kind>:<name>"`, once
/// its objects have their numbers; one naming nothing still there goes.
pub(crate) fn adopt_legacy(cat: &mut Catalog) {
    for (key, text) in cat.take_legacy_comments() {
        let Some((kind, name)) = key.split_once(':') else {
            continue;
        };
        let target = match kind {
            "table" | "view" | "sequence" => {
                relation_oid(cat, name).map(|oid| CommentTarget::Object {
                    class: PG_CLASS,
                    oid,
                })
            }
            "index" => crate::system_catalog::index_for_key(cat, name)
                .and_then(|ci| u32::try_from(ci.oid).ok())
                .map(|oid| CommentTarget::Object {
                    class: PG_CLASS,
                    oid,
                }),
            "column" => name.rsplit_once('.').and_then(|(t, c)| {
                let table = relation_oid(cat, t)?;
                Some(CommentTarget::Column {
                    table,
                    column: String::from(c),
                })
            }),
            "type" | "domain" => type_oid(cat, name).map(|oid| CommentTarget::Object {
                class: PG_TYPE,
                oid,
            }),
            // held by name then, and shown on the first function of that
            // name in the order those binaries kept them
            "function" => cat
                .functions_in_v110_order()
                .into_iter()
                .find(|k| cat.functions().get(k).is_some_and(|f| f.name == name))
                .and_then(|k| cat.oid_of(OidClass::Function, &k))
                .map(|oid| CommentTarget::Object {
                    class: PG_PROC,
                    oid,
                }),
            "schema" => schema_oid(cat, name).map(|oid| CommentTarget::Object {
                class: PG_NAMESPACE,
                oid,
            }),
            "database" => Some(CommentTarget::Database {
                name: String::from(name),
            }),
            _ => None,
        };
        if let Some(target) = target {
            cat.set_comment(target, Some(&text));
        }
    }
}
