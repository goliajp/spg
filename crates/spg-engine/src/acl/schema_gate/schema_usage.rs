//! USAGE on the schemas a statement names its objects in.
//!
//! PostgreSQL 18.6 looks a name written `s.x` up through `s` only with
//! USAGE on `s` (`permission denied for schema s`), before it finds the
//! object or asks who owns it, under IF EXISTS too; a schema that is not
//! there is the lookup's own error. A bare name never meets this, as the
//! search path leaves such schemas off.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use spg_sql::ast::{GrantObject, Statement};
use spg_storage::priv_bits;

use crate::{Engine, EngineError};

impl Engine {
    pub(crate) fn acl_require_written_usage(&self, stmt: &Statement) -> Result<(), EngineError> {
        if let Statement::Grant(g) | Statement::Revoke(g) = stmt
            && let GrantObject::AllInSchema { schemas, .. } = &g.object
        {
            return schemas.iter().try_for_each(|s| self.require_usage_on(s));
        }
        self.require_written_usage(&named_objects(stmt))
    }

    /// USAGE on the schema of each of `names` written with one. A bare
    /// name is bound by now: to a schema on the path, which the role may
    /// use, or to `\0name`, in no schema.
    pub(crate) fn require_written_usage(&self, names: &[&str]) -> Result<(), EngineError> {
        names
            .iter()
            .try_for_each(|k| self.require_usage_on(spg_sql::namespace::schema_of(k)))
    }

    fn require_usage_on(&self, schema: &str) -> Result<(), EngineError> {
        if !self.acts_on_grants_alone()
            || self.sess().speaks_mysql
            || !self.active_catalog().schema_exists(schema)
        {
            return Ok(());
        }
        self.acl_require_schema(schema, priv_bits::USAGE)
    }
}

/// The objects `stmt` names, as keys; `LOCK` asks once it is in a
/// transaction block.
fn named_objects(stmt: &Statement) -> Vec<&str> {
    fn all(v: &[String]) -> Vec<&str> {
        v.iter().map(String::as_str).collect()
    }
    match stmt {
        Statement::DropTable { names, .. }
        | Statement::DropView { names, .. }
        | Statement::DropSequence { names, .. }
        | Statement::DropMaterializedView { names, .. }
        | Statement::DropType { names, .. }
        | Statement::DropDomain { names, .. }
        | Statement::DropObjects { names, .. }
        | Statement::DropIndexes { names, .. } => all(names),
        Statement::DropIndex { name, .. }
        | Statement::DropTrigger { table: name, .. }
        | Statement::DropRule { table: name, .. }
        | Statement::AlterObjectRename { name, .. }
        | Statement::AlterObjectOwner { name, .. }
        | Statement::AlterObjectOther { name, .. }
        | Statement::AlterObjectSetSchema { name, .. }
        | Statement::AlterDomain { name, .. }
        | Statement::CommentOn { name, .. }
        | Statement::AlterTypeRenameValue {
            type_name: name, ..
        }
        | Statement::AlterTypeAddValue {
            type_name: name, ..
        }
        | Statement::AlterTypeAttributes {
            type_name: name, ..
        } => vec![name.as_str()],
        Statement::DropPolicy(p) => vec![p.table.as_str()],
        Statement::AlterTable(a) => vec![a.name.as_str()],
        Statement::AlterSequence(s) => vec![s.name.as_str()],
        Statement::DropFunction { items, .. } => items.iter().map(|(n, _)| n.as_str()).collect(),
        Statement::DropAggregate { items, .. } => items.iter().map(|(n, _)| n.as_str()).collect(),
        Statement::Grant(g) | Statement::Revoke(g) => match &g.object {
            GrantObject::Tables(names)
            | GrantObject::Sequences(names)
            | GrantObject::Types { names, .. } => all(names),
            GrantObject::Functions { names, .. } => names.iter().map(|(n, _)| n.as_str()).collect(),
            _ => Vec::new(),
        },
        _ => crate::missing_names::utility_targets(stmt),
    }
}
