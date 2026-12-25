//! A WITH query that changes rows and is not in the statement's own WITH
//! list, which PostgreSQL 18.6 refuses (0A000) once it has analysed the
//! query's body. MySQL has no such query and calls it a syntax error.

use alloc::string::String;

use spg_sql::ast::{Cte, Statement};
use spg_sql::element_position::{NESTED_WRITE, modifying_with_position};
use spg_sql::lexer::Dialect;
use spg_sql::parser::ParseError;

use super::{Found, Walk};
use crate::EngineError;

pub(super) fn refusal() -> ParseError {
    ParseError {
        message: String::from(NESTED_WRITE),
        token_pos: usize::MAX,
        body_pos: None,
    }
}

/// `e` with the place in `body`, the text of a routine written as a string,
/// when it refuses such a query.
pub(crate) fn in_text(mut e: EngineError, body: &str) -> EngineError {
    if let EngineError::Parse(p) = &mut e
        && p.message == NESTED_WRITE
    {
        p.body_pos = modifying_with_position(body, Dialect::PG)
            .and_then(|at| body.char_indices().nth(at - 1))
            .and_then(|(byte, _)| u32::try_from(byte).ok());
    }
    e
}

/// Whether the first WITH list met in `stmt` is its own; an expression of
/// any other statement holds only nested ones.
pub(super) fn holds_a_list(stmt: &Statement) -> bool {
    matches!(
        stmt,
        Statement::Select(_)
            | Statement::Insert(_)
            | Statement::Update(_)
            | Statement::Delete(_)
            | Statement::Merge(_)
            | Statement::CreateView(_)
            | Statement::CreateMaterializedView(_)
    )
}

impl Walk<'_> {
    /// `cte`, its body walked, changes rows only in the statement's `own_list`.
    pub(super) fn write_at_top(&mut self, cte: &Cte, own_list: bool) -> Found {
        if own_list || !cte.body.is_modifying() {
            return Ok(());
        }
        self.nested_write = true;
        Err(cte.name.clone())
    }
}
