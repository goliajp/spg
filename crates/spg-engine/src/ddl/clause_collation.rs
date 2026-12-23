//! The name a `COLLATE` clause in a PostgreSQL statement gives, resolved
//! before a row is read, as PostgreSQL 18.6's parse analysis resolves it:
//! a name no collation answers to is 42704 at the clause, and a schema
//! that does not exist is 3F000, at Parse as much as at a simple Query.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{SrcToken, Statement};
use spg_sql::parser::ParseError;

use super::collations::{Found, refused};
use crate::{Engine, EngineError};

mod older_position;
mod shadowed_types;
pub(crate) use shadowed_types::{TypePath, body_types, path_generation, temp_types_after_catalog};

impl Engine {
    /// The identity of the collation `name`, written at `token`, names, so
    /// that two spellings of one collation compare equal; refused when it
    /// names none.
    pub(crate) fn resolve_clause_collation(
        &self,
        name: &str,
        token: SrcToken,
    ) -> Result<String, EngineError> {
        self.resolve_clause_collation_in(name, token, false)
    }

    /// [`Self::resolve_clause_collation`]; `stored` for text SPG stored (a
    /// view's body), which, like a statement a log replays, resolves as the
    /// release that accepted it did: a locale this build performs under a
    /// name pg_collation does not list (`de_DE.utf8`, `c`) is that locale.
    pub(crate) fn resolve_clause_collation_in(
        &self,
        name: &str,
        token: SrcToken,
        stored: bool,
    ) -> Result<String, EngineError> {
        let token = if crate::replay_mode::nested() {
            SrcToken::NONE
        } else {
            token
        };
        if stored || crate::replay_mode::active() || crate::replay_mode::stored() {
            return self.resolve_accepted_collation(name, token);
        }
        // `pg_catalog.name`, on the node's token or (an ORDER BY key's) in the
        // name: a built-in, or nothing, whatever the search path finds
        let bare = name.strip_prefix(crate::collate::names::IN_CATALOG);
        if bare.is_some() || token.is_in_catalog() {
            let bare = bare.unwrap_or(name);
            if let Some(row) = super::collations::builtin(bare) {
                return Ok(String::from(row.1));
            }
            let written = alloc::format!("pg_catalog.{bare}");
            return Err(EngineError::At {
                token,
                inner: Box::new(crate::collate::unknown_collation_error(&written, false)),
            });
        }
        let refusal = match self.find_collation(name) {
            Ok(Some(Found::User(key))) => return Ok(self.made_identity(key)),
            Ok(Some(Found::Builtin(_, builtin))) => return Ok(String::from(builtin)),
            Err(schema) => refused(schema),
            // only a row of pg_collation: not a locale this build would
            // perform under another spelling (`de_DE.utf8`, `c`)
            Ok(None) => crate::collate::unknown_collation_error(name, false),
        };
        Err(EngineError::At {
            token,
            inner: Box::new(refusal),
        })
    }

    /// The collation `name` names as releases before this one resolved it:
    /// the `pg_catalog.` dropped, and a locale this build knows accepted
    /// under any spelling but MySQL's and SPG's own.
    fn resolve_accepted_collation(
        &self,
        name: &str,
        token: SrcToken,
    ) -> Result<String, EngineError> {
        let name = name
            .strip_prefix(crate::collate::names::IN_CATALOG)
            .unwrap_or(name);
        let refusal = match self.find_collation(name) {
            Ok(Some(Found::User(key))) => return Ok(self.made_identity(key)),
            Ok(Some(Found::Builtin(_, builtin))) => return Ok(String::from(builtin)),
            Err(schema) => refused(schema),
            Ok(None) if crate::collate::is_known(name) && !foreign(name) => {
                return Ok(String::from(name));
            }
            Ok(None) => crate::collate::unknown_collation_error(name, false),
        };
        Err(EngineError::At {
            token,
            inner: Box::new(refusal),
        })
    }

    /// `sql` parsed as the session speaks it, `readonly` as
    /// [`spg_sql::parser::parse_readonly_noting`] reads it. On PostgreSQL's
    /// wire the parser refuses MySQL's and SPG's collation spellings wherever
    /// they stand; a name a user made a collation under is left to resolve to
    /// it, and one over an operand whose type takes no collation to the type
    /// check, as PostgreSQL 18.6 refuses the type first. A statement a log
    /// replays is read as the release that logged it read it. A bare type
    /// name the search path finds as a user type before `pg_catalog` names
    /// that type.
    pub(crate) fn parse_leaving_collations(
        &self,
        sql: &str,
        readonly: bool,
    ) -> Result<(Statement, Vec<String>), ParseError> {
        let parsed = (self.parse_collations_left(sql, readonly))
            .map_err(|e| self.sequence_type_named(sql, e))?;
        // a client's text only: a log or an older release may hold such a cast
        let client = !crate::replay_mode::active()
            && !crate::replay_mode::nested()
            && !self.sess().older_release_statement;
        let dialect = crate::replay_mode::as_printed(self.sql_dialect());
        if client && !dialect.speaks_mysql {
            crate::zero_length_casts::refuse(sql, dialect)?;
        }
        Ok(parsed)
    }

    fn parse_collations_left(
        &self,
        sql: &str,
        readonly: bool,
    ) -> Result<(Statement, Vec<String>), ParseError> {
        let dialect = crate::replay_mode::as_printed(self.sql_dialect());
        let logged = crate::replay_mode::active();
        let types = self.parse_types();
        if logged && dialect.older_release {
            let (stmt, notices, calls) =
                spg_sql::parser::parse_older_logged(sql, dialect, readonly, &types)?;
            self.refuse_two_positions(&stmt, calls)?;
            return Ok((stmt, notices));
        }
        let parse = |left: &[String]| {
            spg_sql::parser::parse_noting_placed(sql, dialect, (readonly, logged), (left, &types))
        };
        let mut left = Vec::new();
        loop {
            let parsed = parse(&left);
            let name = match &parsed {
                Err(e) if !dialect.speaks_mysql => refused_spelling(&e.message),
                _ => None,
            };
            let Some(name) = name.filter(|n| !left.contains(n)) else {
                return parsed;
            };
            let made = matches!(self.find_collation(&name), Ok(Some(Found::User(_))));
            left.push(name);
            if made {
                continue;
            }
            return match parse(&left) {
                Ok((stmt, notices)) if self.type_refused_first(&stmt) => Ok((stmt, notices)),
                _ => parsed,
            };
        }
    }

    /// Whether `stmt` is refused for a type that takes no COLLATE before
    /// any collation name is resolved.
    fn type_refused_first(&self, stmt: &Statement) -> bool {
        let refused =
            |e: EngineError| alloc::format!("{e}").contains("collations are not supported by type");
        let cat = self.active_catalog();
        match stmt {
            Statement::Select(s) => {
                crate::operand_types::check(s, &crate::select::from_columns(cat, s), cat, false)
                    .is_err_and(refused)
            }
            _ => crate::collate_assign::dml_types::refused_first(self, stmt).is_err_and(refused),
        }
    }

    /// Whether a declared `written` names no row of pg_collation and no
    /// collation a user made, as an unquoted `C` folded to `c` or a locale's
    /// other spelling (`de_DE.utf8`) does: on PostgreSQL's wire it names
    /// nothing. MySQL's and SPG's own spellings are left to the dialect, and
    /// text an older release logged or stored declares it as that release did.
    pub(crate) fn unlisted_declared(&self, written: &str) -> bool {
        !self.sess().speaks_mysql
            && !crate::replay_mode::active()
            && !crate::replay_mode::older_release()
            && !crate::replay_mode::stored()
            && !foreign(written)
            && matches!(self.find_collation(written), Ok(None))
    }

    /// The identity a column declaring the collation keyed `key` brings.
    pub(super) fn made_identity(&self, key: String) -> String {
        let cat = self.active_catalog();
        let performed = cat.collation(&key).map(|c| c.performed_as.as_str());
        match (self.collation_oid(&key), performed) {
            (Some(oid), Some(performed)) => {
                crate::collate_identity::made(oid, performed, spg_sql::namespace::bare_of(&key))
            }
            _ => key,
        }
    }

    /// The refusal of a column's `COLLATE written` (resolved to `name`),
    /// the `nth` COLLATE of the statement: on PostgreSQL's wire a missing
    /// schema is named (3F000), and either error points at the clause.
    pub(crate) fn undeclarable_collation(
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

/// SPG's and MySQL's spellings, which PostgreSQL has no collation for.
fn foreign(name: &str) -> bool {
    let lc = name.to_ascii_lowercase();
    spg_sql::charset::is_mysql_collation(&lc)
        || matches!(lc.as_str(), "binary" | "case_insensitive" | "nocase")
}

/// The name the parser's refusal of a MySQL or SPG collation spelling gives.
fn refused_spelling(message: &str) -> Option<String> {
    message
        .strip_prefix("collation \"")?
        .strip_suffix("\" for encoding \"UTF8\" does not exist")
        .map(String::from)
}
