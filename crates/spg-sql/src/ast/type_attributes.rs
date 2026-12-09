//! `ALTER TYPE name` actions on a composite type's attributes.

use alloc::string::String;
use core::fmt;

use super::{ColumnTypeName, quote_ident};

/// One action of `ALTER TYPE name action [, …]`, or its `RENAME ATTRIBUTE`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum AttributeAction {
    /// `ADD ATTRIBUTE name type`; `user_type` is the written name of a type
    /// that is not built in.
    Add {
        name: String,
        ty: ColumnTypeName,
        user_type: Option<String>,
        /// the collation it declares, as written, the `[]`s its type wrote, and the
        /// `atttypmod` its type declares beyond `ty` (-1 for none)
        collation: Option<String>,
        ndims: u8,
        typmod: i32,
    },
    /// `DROP ATTRIBUTE [IF EXISTS] name`.
    Drop { name: String, if_exists: bool },
    /// `ALTER ATTRIBUTE name [SET DATA] TYPE type`.
    SetType {
        name: String,
        ty: ColumnTypeName,
        user_type: Option<String>,
        collation: Option<String>,
        ndims: u8,
        typmod: i32,
    },
    /// `RENAME ATTRIBUTE from TO to`.
    Rename { from: String, to: String },
}

impl fmt::Display for AttributeAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let collate = |c: &Option<String>| {
            c.as_ref().map_or_else(String::new, |c| {
                alloc::format!(" COLLATE {}", quote_ident(c))
            })
        };
        let shown = |ty: &ColumnTypeName, user: &Option<String>| match user {
            Some(u) => u.clone(),
            None => alloc::format!("{ty}"),
        };
        match self {
            Self::Add {
                name,
                ty,
                user_type,
                collation,
                ..
            } => write!(
                f,
                "ADD ATTRIBUTE {} {}{}",
                quote_ident(name),
                shown(ty, user_type),
                collate(collation)
            ),
            Self::Drop { name, if_exists } => write!(
                f,
                "DROP ATTRIBUTE {}{}",
                if *if_exists { "IF EXISTS " } else { "" },
                quote_ident(name)
            ),
            Self::SetType {
                name,
                ty,
                user_type,
                collation,
                ..
            } => write!(
                f,
                "ALTER ATTRIBUTE {} TYPE {}{}",
                quote_ident(name),
                shown(ty, user_type),
                collate(collation)
            ),
            Self::Rename { from, to } => write!(
                f,
                "RENAME ATTRIBUTE {} TO {}",
                quote_ident(from),
                quote_ident(to)
            ),
        }
    }
}
