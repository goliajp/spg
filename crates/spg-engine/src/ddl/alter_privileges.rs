//! What `RENAME`, `SET SCHEMA` and `OWNER TO` ask of a role besides being
//! able to act as the owner, in PostgreSQL 18.6's order (measured): `SET
//! SCHEMA` needs CREATE on the target schema, before ownership unless the
//! object is a relation; after ownership, a
//! rename needs CREATE on the object's schema (a type's does not), and a
//! new owner must be a role the current one can become, holding CREATE on
//! that schema.

use spg_sql::ast::{AlterObjectKind, AlterTableStatement, AlterTableTarget, Statement};
use spg_sql::namespace::schema_of;

use crate::{Engine, EngineError};

pub(crate) mod drop_kind;
pub(crate) mod relation_kind;
pub(crate) mod system_relations;

impl Engine {
    /// The checks for `stmt` when it is one of those forms; a superuser
    /// never reaches here.
    pub(crate) fn acl_require_alter_privileges(&self, stmt: &Statement) -> Result<(), EngineError> {
        match stmt {
            Statement::AlterObjectSetSchema {
                kind,
                name,
                args,
                schema,
                ..
            } => {
                // a relation's owner is settled first, another object's after
                let relation = matches!(
                    kind,
                    AlterObjectKind::View
                        | AlterObjectKind::MaterializedView
                        | AlterObjectKind::Sequence
                );
                if relation {
                    self.require_alter_owner(*kind, name, args.as_deref())?;
                }
                if self.active_catalog().schema_exists(schema) {
                    self.require_create_on_target(schema)?;
                }
                self.require_alter_owner(*kind, name, args.as_deref())?;
            }
            // a database's rename checks its own (`rename_database`)
            Statement::AlterObjectRename {
                kind: AlterObjectKind::Database,
                ..
            } => {}
            Statement::AlterObjectRename {
                kind, name, args, ..
            } => {
                let at = self.require_alter_owner(*kind, name, args.as_deref())?;
                if let Some(schema) = at.filter(|_| !matches!(kind, AlterObjectKind::Type)) {
                    self.require_schema_create_for(&schema, None)?;
                }
            }
            // a database's owner checks its own (`alter_database_owner`)
            Statement::AlterObjectOwner {
                kind: AlterObjectKind::Database,
                ..
            } => {}
            Statement::AlterObjectOwner {
                kind,
                name,
                args,
                role,
                ..
            } => {
                if let Some(schema) = self.require_alter_owner(*kind, name, args.as_deref())? {
                    self.require_new_owner(&self.role_named_by(role), &schema)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// CREATE on the schema `SET SCHEMA` moves to, refused with no caret at
    /// its name, as on PostgreSQL.
    pub(crate) fn require_create_on_target(&self, schema: &str) -> Result<(), EngineError> {
        self.require_schema_create_for(schema, None)
            .map_err(|_| EngineError::Raised {
                sqlstate: "42501".into(),
                message: alloc::format!("permission denied for schema {schema}"),
            })
    }

    /// The same for the forms `ALTER TABLE` has, once ownership is settled.
    pub(crate) fn acl_require_alter_table_privileges(
        &self,
        a: &AlterTableStatement,
    ) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        if cat.get(&a.name).is_none() {
            return Ok(());
        }
        let key = cat.path_key(&a.name).unwrap_or_else(|| a.name.clone());
        let schema = schema_of(&key);
        for target in &a.targets {
            match target {
                AlterTableTarget::RenameTable { .. } => {
                    self.require_schema_create_for(schema, None)?;
                }
                AlterTableTarget::SetSchema(to) if cat.schema_exists(to) => {
                    self.require_create_on_target(to)?;
                }
                AlterTableTarget::OwnerTo { role } => {
                    self.require_new_owner(&self.role_named_by(role), schema)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn require_new_owner(&self, role: &str, schema: &str) -> Result<(), EngineError> {
        self.require_can_set_role(role)?;
        self.require_schema_create_for(schema, Some(role))
    }
}
