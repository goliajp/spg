//! `CREATE SCHEMA`.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use super::{
    CreateIndexStatement, CreateTableStatement, CreateViewStatement, RoleSpec, quote_ident,
};

/// `CREATE SCHEMA [IF NOT EXISTS] [name] [AUTHORIZATION role]`. Schemas are
/// a namespace registry: `schema.table` names a relation in that schema, and
/// pg_dump's multi-schema output restores. `AUTHORIZATION` names the owner;
/// with no name the schema is called after that role.
#[derive(Debug, Clone, PartialEq)]
pub struct CreateSchemaStatement {
    pub name: Option<String>,
    pub authorization: Option<RoleSpec>,
    pub if_not_exists: bool,
    /// Declarations in written order. Execution groups them by kind.
    pub elements: Vec<CreateSchemaElement>,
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
        for element in &self.elements {
            write!(f, " {element}")?;
        }
        Ok(())
    }
}

/// A declaration nested in `CREATE SCHEMA`.
#[derive(Debug, Clone, PartialEq)]
pub enum CreateSchemaElement {
    Table(Box<CreateTableStatement>),
    View(Box<CreateViewStatement>),
    Index(Box<CreateIndexStatement>),
}

impl fmt::Display for CreateSchemaElement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Table(table) => table.fmt(f),
            Self::View(view) => view.fmt(f),
            Self::Index(index) => index.fmt(f),
        }
    }
}
