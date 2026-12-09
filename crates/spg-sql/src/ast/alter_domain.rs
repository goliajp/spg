//! The actions `ALTER DOMAIN` takes.

use alloc::string::String;

use super::Expr;

/// v7.39 (round 260) — the `ALTER DOMAIN` actions SPG implements.
#[derive(Debug, Clone, PartialEq)]
pub enum AlterDomainAction {
    AddConstraint {
        name: Option<String>,
        check: Expr,
        not_valid: bool,
    },
    AddNotNull(Option<String>),
    ValidateConstraint(String),
    /// `RENAME CONSTRAINT <from> TO <to>`.
    RenameConstraint(String, String),
    DropConstraint {
        name: String,
        if_exists: bool,
    },
    SetDefault(Expr),
    DropDefault,
    SetNotNull,
    DropNotNull,
    RenameTo(String),
    /// `SET SCHEMA <schema>`.
    SetSchema(String),
}
