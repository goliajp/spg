//! The comments PostgreSQL 18.6 keeps in `pg_shdescription`, on what every
//! database shares: a database's and a role's, read with
//! `shobj_description`. The databases it is made with describe themselves
//! until a COMMENT replaces it.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, CommentTarget, DataType, Row, Value};

use crate::role_directory::RoleDirectory;
use crate::{Engine, EngineError};

pub(crate) const PG_AUTHID: u32 = 1260;
const PG_DATABASE: u32 = 1262;

/// The description a database PostgreSQL is made with gives itself.
pub(crate) fn builtin_database_description(name: &str) -> Option<&'static str> {
    match name {
        "postgres" => Some("default administrative connection database"),
        "template1" => Some("default template for new databases"),
        "template0" => Some("unmodifiable empty database"),
        _ => None,
    }
}

impl Engine {
    /// `COMMENT ON ROLE name`'s target, refused as PostgreSQL refuses it.
    pub(crate) fn role_comment_target(&self, name: &str) -> Result<CommentTarget, EngineError> {
        let oid = RoleDirectory::of(self).oid_of(name).ok_or_else(|| {
            EngineError::Unsupported(alloc::format!("role \"{name}\" does not exist"))
        })?;
        let detail = if self.is_superuser() {
            None
        } else if !self.role_flags(self.current_role()).createrole {
            Some(String::from(
                "The current user must have the CREATEROLE attribute.",
            ))
        } else if !self.effective_users().has_admin(self.current_role(), name) {
            Some(alloc::format!(
                "The current user must have the ADMIN option on role \"{name}\"."
            ))
        } else {
            None
        };
        if let Some(detail) = detail {
            return Err(EngineError::Unsupported(alloc::format!(
                "permission denied DETAIL: {detail}"
            )));
        }
        Ok(CommentTarget::Object {
            class: PG_AUTHID,
            oid: u32::try_from(oid).unwrap_or(0),
        })
    }

    /// `pg_shdescription`: each database's description and each role's
    /// comment; an empty comment hides a database's own.
    pub(crate) fn synth_pg_shdescription(&self) -> (Vec<ColumnSchema>, Vec<Row<'static>>) {
        let schema = alloc::vec![
            ColumnSchema::new("objoid", DataType::BigInt, false),
            ColumnSchema::new("classoid", DataType::BigInt, false),
            ColumnSchema::new("description", DataType::Text, false),
        ];
        let row = |oid: i64, class: u32, text: &str| {
            Row::new(alloc::vec![
                Value::BigInt(oid),
                Value::BigInt(i64::from(class)),
                Value::text(String::from(text)),
            ])
        };
        let cat = self.active_catalog();
        let mut rows = Vec::new();
        for (oid, db) in crate::system_catalog::databases(self) {
            let target = CommentTarget::Database { name: db.clone() };
            let text = cat.comments().get(&target).map(String::as_str);
            if let Some(t) = text
                .or_else(|| builtin_database_description(&db))
                .filter(|t| !t.is_empty())
            {
                rows.push(row(oid, PG_DATABASE, t));
            }
        }
        for role in RoleDirectory::of(self).entries() {
            let target = CommentTarget::Object {
                class: PG_AUTHID,
                oid: u32::try_from(role.oid).unwrap_or(0),
            };
            if let Some(t) = cat.comments().get(&target).filter(|t| !t.is_empty()) {
                rows.push(row(role.oid, PG_AUTHID, t));
            }
        }
        (schema, rows)
    }

    /// `shobj_description(oid, catalog)`.
    pub(crate) fn shared_description(&self, oid: i64, catalog: &str) -> Value<'static> {
        let class = match catalog {
            "pg_database" => PG_DATABASE,
            "pg_authid" => PG_AUTHID,
            _ => return Value::Null,
        };
        let (_, rows) = self.synth_pg_shdescription();
        rows.into_iter()
            .find(|r| {
                matches!((&r.values[0], &r.values[1]),
                    (Value::BigInt(o), Value::BigInt(c)) if *o == oid && *c == i64::from(class))
            })
            .map_or(Value::Null, |r| r.values[2].clone())
    }
}
