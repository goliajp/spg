//! `CREATE SCHEMA`.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use super::{CreateTableStatement, RoleSpec, quote_ident};

/// `CREATE SCHEMA [IF NOT EXISTS] [name] [AUTHORIZATION role]`. Schemas are
/// a namespace registry: `schema.table` names a relation in that schema, and
/// pg_dump's multi-schema output restores. `AUTHORIZATION` names the owner;
/// with no name the schema is called after that role.
#[derive(Debug, Clone, PartialEq)]
pub struct CreateSchemaStatement {
    pub name: Option<String>,
    pub authorization: Option<RoleSpec>,
    pub if_not_exists: bool,
    /// Ordinary table declarations that run in the newly created schema.
    pub tables: Vec<CreateTableStatement>,
}

impl fmt::Display for CreateSchemaStatement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CREATE SCHEMA")?;
        if self.if_not_exists {
            f.write_str(" IF NOT EXISTS")?;
        }
        if let Some(n) = &self.name {
            write!(f, " {}", quote_ident(n))?;
        }
        if let Some(r) = &self.authorization {
            write!(f, " AUTHORIZATION {r}")?;
        }
        for table in &self.tables {
            write!(f, " {table}")?;
        }
        Ok(())
    }
}
