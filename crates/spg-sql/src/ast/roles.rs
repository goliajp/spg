//! `ALTER ROLE`: its attributes, password and name.

use core::fmt;

use super::{Statement, quote_ident};

pub(super) fn fmt(s: &Statement, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match s {
        Statement::AlterRoleAttributes {
            name,
            login,
            inherit,
            superuser,
            password,
        } => {
            write!(f, "ALTER ROLE {}", quote_ident(name))?;
            for (on, yes, no) in [
                (login, "LOGIN", "NOLOGIN"),
                (inherit, "INHERIT", "NOINHERIT"),
                (superuser, "SUPERUSER", "NOSUPERUSER"),
            ] {
                if let Some(on) = on {
                    write!(f, " {}", if *on { yes } else { no })?;
                }
            }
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
