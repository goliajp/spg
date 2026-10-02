//! `ALTER DEFAULT PRIVILEGES`.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use super::{GrantPriv, RoleSpec, quote_ident};

/// The kind of object a default privilege covers, by PostgreSQL's
/// `pg_default_acl.defaclobjtype` letter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultPrivObjects {
    Tables,
    Sequences,
    Functions,
    Types,
    Schemas,
}

impl DefaultPrivObjects {
    #[must_use]
    pub const fn letter(self) -> u8 {
        match self {
            Self::Tables => b'r',
            Self::Sequences => b'S',
            Self::Functions => b'f',
            Self::Types => b'T',
            Self::Schemas => b'n',
        }
    }

    const fn word(self) -> &'static str {
        match self {
            Self::Tables => "TABLES",
            Self::Sequences => "SEQUENCES",
            Self::Functions => "FUNCTIONS",
            Self::Types => "TYPES",
            Self::Schemas => "SCHEMAS",
        }
    }
}

/// `ALTER DEFAULT PRIVILEGES [FOR ROLE r, …] [IN SCHEMA s, …]
/// {GRANT … TO … [WITH GRANT OPTION] | REVOKE [GRANT OPTION FOR] … FROM …}`.
/// No role means the current one; no privilege means ALL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlterDefaultPrivilegesStatement {
    pub roles: Vec<String>,
    pub schemas: Vec<String>,
    pub grant: bool,
    pub grant_option: bool,
    pub privileges: Vec<GrantPriv>,
    pub objects: DefaultPrivObjects,
    pub grantees: Vec<RoleSpec>,
}

impl fmt::Display for AlterDefaultPrivilegesStatement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let list = |v: &[String]| {
            v.iter()
                .map(|n| quote_ident(n))
                .collect::<Vec<_>>()
                .join(", ")
        };
        f.write_str("ALTER DEFAULT PRIVILEGES")?;
        if !self.roles.is_empty() {
            write!(f, " FOR ROLE {}", list(&self.roles))?;
        }
        if !self.schemas.is_empty() {
            write!(f, " IN SCHEMA {}", list(&self.schemas))?;
        }
        f.write_str(if self.grant { " GRANT " } else { " REVOKE " })?;
        if !self.grant && self.grant_option {
            f.write_str("GRANT OPTION FOR ")?;
        }
        if self.privileges.is_empty() {
            f.write_str("ALL")?;
        } else {
            let words: Vec<&str> = self.privileges.iter().map(|p| p.word.as_str()).collect();
            f.write_str(&words.join(", "))?;
        }
        write!(
            f,
            " ON {} {} ",
            self.objects.word(),
            if self.grant { "TO" } else { "FROM" }
        )?;
        let grantees: Vec<String> = self
            .grantees
            .iter()
            .map(|g| alloc::format!("{g}"))
            .collect();
        f.write_str(&grantees.join(", "))?;
        if self.grant && self.grant_option {
            f.write_str(" WITH GRANT OPTION")?;
        }
        Ok(())
    }
}
