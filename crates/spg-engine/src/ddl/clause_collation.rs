//! The name a `COLLATE` clause in a PostgreSQL statement gives, resolved
//! before a row is read, as PostgreSQL 18.6's parse analysis resolves it:
//! a name no collation answers to is 42704 at the clause, and a schema
//! that does not exist is 3F000, at Parse as much as at a simple Query.

use alloc::boxed::Box;

use spg_sql::ast::SrcToken;

use super::collations::refused;
use crate::{Engine, EngineError};

/// SPG's and MySQL's spellings, which PostgreSQL has no collation for.
fn foreign(name: &str) -> bool {
    let lc = name.to_ascii_lowercase();
    spg_sql::charset::is_mysql_collation(&lc)
        || matches!(lc.as_str(), "binary" | "case_insensitive" | "nocase")
}

impl Engine {
    /// Refuse `name`, written at `token`, when it names no collation.
    pub(crate) fn resolve_clause_collation(
        &self,
        name: &str,
        token: SrcToken,
    ) -> Result<(), EngineError> {
        let refusal = match self.find_collation(name) {
            Ok(Some(_)) => return Ok(()),
            Err(schema) => refused(schema),
            // a locale this build performs, spelled the POSIX way
            Ok(None) if crate::collate::is_known(name) && !foreign(name) => return Ok(()),
            Ok(None) => crate::collate::unknown_collation_error(name, false),
        };
        Err(EngineError::At {
            token,
            inner: Box::new(refusal),
        })
    }

    /// The refusal of a column's `COLLATE written` (resolved to `name`),
    /// the `nth` COLLATE of the statement: on PostgreSQL's wire a missing
    /// schema is named (3F000), and either error points at the clause.
    pub(super) fn undeclarable_collation(
        &self,
        written: &str,
        name: &str,
        nth: usize,
    ) -> EngineError {
        if self.sess().speaks_mysql {
            return crate::collate::unknown_collation_error(name, true);
        }
        let inner = match self.find_collation(written) {
            Err(schema) => refused(schema),
            Ok(_) => crate::collate::unknown_collation_error(name, false),
        };
        EngineError::Located {
            at: spg_sql::element_position::Element::Word {
                from: 0,
                word: "collate".into(),
                nth,
            },
            inner: Box::new(inner),
        }
    }
}
