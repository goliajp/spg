//! The procedural languages SPG ships, as PostgreSQL 18.6 does: `internal`,
//! `c` and `sql`, which the system requires, and `plpgsql`, which its
//! extension requires. None can be dropped; any other name does not exist.

use alloc::string::String;

use crate::{Engine, EngineError};

fn refused(code: &'static str, message: String) -> EngineError {
    EngineError::Raised {
        sqlstate: code.into(),
        message,
    }
}

fn missing(name: &str) -> EngineError {
    refused(
        "42704",
        alloc::format!("language \"{name}\" does not exist"),
    )
}

fn shipped(name: &str) -> bool {
    ["internal", "c", "sql", "plpgsql"].contains(&name)
}

/// `pg_language`'s own oid, the class of a comment on a language.
pub(crate) const PG_LANGUAGE: u32 = 2612;

/// A shipped language's oid, as PostgreSQL numbers it.
pub(crate) fn language_oid(name: &str) -> Result<u32, EngineError> {
    match name {
        "internal" => Ok(12),
        "c" => Ok(13),
        "sql" => Ok(14),
        "plpgsql" => Ok(13647),
        _ => Err(missing(name)),
    }
}

impl Engine {
    /// `DROP LANGUAGE [IF EXISTS] <l>`: a shipped language is refused, any
    /// other does not exist, and with IF EXISTS that is a NOTICE.
    pub(crate) fn drop_language(&mut self, names: &[String]) -> Result<(), EngineError> {
        let (if_exists, names) = match names.split_first() {
            Some((first, rest)) if first.is_empty() => (true, rest),
            _ => (false, names),
        };
        let Some(n) = names.first() else {
            return Ok(());
        };
        let lc = n.to_ascii_lowercase();
        match lc.as_str() {
            "plpgsql" => Err(refused(
                "2BP01",
                alloc::format!(
                    "cannot drop language {lc} because extension {lc} requires it\n\
                     HINT:  You can drop extension {lc} instead."
                ),
            )),
            _ if shipped(&lc) => Err(refused(
                "2BP01",
                alloc::format!(
                    "cannot drop language {lc} because it is required by the database system"
                ),
            )),
            _ if if_exists => {
                self.notice(alloc::format!("language \"{n}\" does not exist, skipping"));
                Ok(())
            }
            _ => Err(missing(n)),
        }
    }

    /// `ALTER LANGUAGE <l> …`: the language must exist.
    pub(crate) fn alter_language(&self, names: &[String]) -> Result<(), EngineError> {
        match names.first() {
            Some(n) if !shipped(&n.to_ascii_lowercase()) => Err(missing(n)),
            _ => Ok(()),
        }
    }
}
