//! `ALTER ROLE`: its attributes, password and name.

use alloc::string::String;
use core::fmt;

use super::{Statement, quote_ident};

/// The attributes `CREATE ROLE` and `ALTER ROLE` set; `None` = not said.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoleAttrs {
    pub login: Option<bool>,
    pub inherit: Option<bool>,
    pub superuser: Option<bool>,
    pub createdb: Option<bool>,
    pub createrole: Option<bool>,
    pub replication: Option<bool>,
    pub bypassrls: Option<bool>,
    pub conn_limit: Option<i32>,
    /// The timestamp as written; the engine reads it in the session's zone.
    pub valid_until: Option<String>,
}

impl RoleAttrs {
    /// The `[NO]X` keywords and the slot each sets.
    pub fn flag(&mut self, word: &str) -> Option<(&mut Option<bool>, bool)> {
        let w = word.to_ascii_lowercase();
        let (on, base) = w
            .strip_prefix("no")
            .map_or((true, w.as_str()), |b| (false, b));
        let slot = match base {
            "login" => &mut self.login,
            "inherit" => &mut self.inherit,
            "superuser" => &mut self.superuser,
            "createdb" => &mut self.createdb,
            "createrole" => &mut self.createrole,
            "replication" => &mut self.replication,
            "bypassrls" => &mut self.bypassrls,
            _ => return None,
        };
        Some((slot, on))
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

impl fmt::Display for RoleAttrs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (on, word) in [
            (self.login, "LOGIN"),
            (self.inherit, "INHERIT"),
            (self.superuser, "SUPERUSER"),
            (self.createdb, "CREATEDB"),
            (self.createrole, "CREATEROLE"),
            (self.replication, "REPLICATION"),
            (self.bypassrls, "BYPASSRLS"),
        ] {
            if let Some(on) = on {
                write!(f, " {}{word}", if on { "" } else { "NO" })?;
            }
        }
        if let Some(n) = self.conn_limit {
            write!(f, " CONNECTION LIMIT {n}")?;
        }
        if let Some(t) = &self.valid_until {
            write!(f, " VALID UNTIL '{}'", t.replace('\'', "''"))?;
        }
        Ok(())
    }
}

pub(super) fn fmt(s: &Statement, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match s {
        Statement::AlterRoleAttributes {
            name,
            attrs,
            password,
        } => {
            write!(f, "ALTER ROLE {}{attrs}", quote_ident(name))?;
            match password {
                Some(Some(_)) => f.write_str(" PASSWORD '<redacted>'"),
                Some(None) => f.write_str(" PASSWORD NULL"),
                None => Ok(()),
            }
        }
        Statement::AlterRoleRename { name, new_name } => write!(
            f,
            "ALTER ROLE {} RENAME TO {}",
            quote_ident(name),
            quote_ident(new_name)
        ),
        Statement::AlterRolePassword { name, password } => {
            write!(f, "ALTER ROLE {}", quote_ident(name))?;
            match password {
                Some(_) => f.write_str(" PASSWORD '<redacted>'"),
                None => f.write_str(" PASSWORD NULL"),
            }
        }
        _ => unreachable!("roles::fmt is called for ALTER ROLE statements"),
    }
}
