//! `ALTER {VIEW | SEQUENCE | FUNCTION | …} <name> …`: renaming, a new
//! owner, a move to another schema, or a form SPG takes without performing.

use alloc::string::String;
use core::fmt;

use super::{Statement, quote_ident};

pub(crate) fn fmt(stmt: &Statement, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let (kind, name, args, if_exists) = match stmt {
        Statement::AlterObjectRename {
            kind,
            name,
            args,
            if_exists,
            ..
        }
        | Statement::AlterObjectOwner {
            kind,
            name,
            args,
            if_exists,
            ..
        }
        | Statement::AlterObjectOther {
            kind,
            name,
            args,
            if_exists,
            ..
        }
        | Statement::AlterObjectSetSchema {
            kind,
            name,
            args,
            if_exists,
            ..
        } => (kind, name, args, *if_exists),
        _ => unreachable!("not an ALTER of a named object"),
    };
    let sig: String = args
        .as_ref()
        .map(|a| alloc::format!("({})", a.join(", ")))
        .unwrap_or_default();
    let flag = if if_exists { "IF EXISTS " } else { "" };
    write!(
        f,
        "ALTER {} {flag}{}{sig}",
        kind.keyword(),
        quote_ident(name)
    )?;
    match stmt {
        Statement::AlterObjectRename { new_name, .. } => {
            write!(f, " RENAME TO {}", quote_ident(new_name))
        }
        Statement::AlterObjectOwner { role, .. } => write!(f, " OWNER TO {role}"),
        Statement::AlterObjectSetSchema { schema, .. } => {
            write!(f, " SET SCHEMA {}", quote_ident(schema))
        }
        _ => Ok(()),
    }
}
