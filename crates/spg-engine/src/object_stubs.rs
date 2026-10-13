//! Objects SPG has no machinery for — tablespaces and access methods —
//! answered as PostgreSQL 18.6 answers for the ones it has (the built-in
//! tablespaces and access methods), and with a WARNING where a dump makes
//! one, so it restores without SPG claiming the object exists.

use alloc::string::String;

use crate::{Engine, EngineError};

/// The access methods PostgreSQL is made with, all of which SPG lists.
const BUILTIN_AMS: [&str; 7] = ["heap", "btree", "hash", "gist", "gin", "spgist", "brin"];

/// `names` with a leading empty name for `IF EXISTS`.
fn if_exists(names: &[String]) -> (bool, &[String]) {
    match names.split_first() {
        Some((first, rest)) if first.is_empty() => (true, rest),
        _ => (false, names),
    }
}

impl Engine {
    /// `CREATE TABLESPACE … LOCATION '<at>'`.
    pub(crate) fn create_tablespace_stub(&mut self, at: &str) -> Result<(), EngineError> {
        if !at.starts_with('/') {
            return Err(EngineError::Unsupported(String::from(
                "tablespace location must be an absolute path",
            )));
        }
        self.warning(String::from(
            "tablespaces are not provided by this build; SPG accepts the statement so a \
             dump restores, but every relation stays in the data directory",
        ));
        Ok(())
    }

    /// `DROP` or `ALTER TABLESPACE`: only the built-in ones exist.
    pub(crate) fn tablespace_named(&mut self, names: &[String]) -> Result<(), EngineError> {
        let (skip, names) = if_exists(names);
        let Some(n) = names.first() else {
            return Ok(());
        };
        if n == "pg_default" || n == "pg_global" {
            return Err(EngineError::Unsupported(alloc::format!(
                "permission denied for tablespace {n}"
            )));
        }
        if skip {
            self.notice(alloc::format!(
                "tablespace \"{n}\" does not exist, skipping"
            ));
            return Ok(());
        }
        Err(EngineError::Unsupported(alloc::format!(
            "tablespace \"{n}\" does not exist"
        )))
    }

    /// `CREATE ACCESS METHOD <n> …`.
    pub(crate) fn create_access_method_stub(&mut self, name: &str) -> Result<(), EngineError> {
        if BUILTIN_AMS.contains(&name) {
            return Err(EngineError::Unsupported(alloc::format!(
                "access method \"{name}\" already exists"
            )));
        }
        self.warning(String::from(
            "access methods are not provided by this build; SPG accepts the statement so \
             a dump restores, but the access method does not exist",
        ));
        Ok(())
    }

    /// `DROP ACCESS METHOD [IF EXISTS] <n>`.
    pub(crate) fn drop_access_method_stub(&mut self, names: &[String]) -> Result<(), EngineError> {
        let (skip, names) = if_exists(names);
        for n in names {
            if BUILTIN_AMS.contains(&n.as_str()) {
                return Err(EngineError::Unsupported(alloc::format!(
                    "cannot drop access method {n} because it is required by the database system"
                )));
            }
            if !skip {
                return Err(EngineError::Unsupported(alloc::format!(
                    "access method \"{n}\" does not exist"
                )));
            }
            self.notice(alloc::format!(
                "access method \"{n}\" does not exist, skipping"
            ));
        }
        Ok(())
    }
}
