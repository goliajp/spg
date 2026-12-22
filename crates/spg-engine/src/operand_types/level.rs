//! The operand checks of a SELECT and of the ones nested in it, where a
//! relation missing from a level comes before that level's operands.

use spg_sql::ast::SelectStatement;
use spg_storage::{Catalog, ColumnSchema};

use super::{check_level, subqueries};
use crate::EngineError;

/// [`super::check`] for a SELECT whose relations were not looked up yet: at each
/// level, one missing from its WITH or FROM is refused first.
pub(crate) fn check_after_from(
    engine: &crate::Engine,
    stmt: &SelectStatement,
    cols: &[ColumnSchema],
    cat: &Catalog,
) -> Result<(), EngineError> {
    if crate::replay_mode::older_release() {
        return Ok(());
    }
    let mysql = engine.sess().speaks_mysql;
    let level = Level {
        engine,
        stmt,
        outer: None,
    };
    level.check(cols, cat, mysql)
}

/// A SELECT and the ones it is nested in, whose WITH queries it can read.
pub(super) struct Level<'a> {
    pub(super) engine: &'a crate::Engine,
    pub(super) stmt: &'a SelectStatement,
    pub(super) outer: Option<&'a Level<'a>>,
}

impl Level<'_> {
    pub(super) fn check(
        &self,
        cols: &[ColumnSchema],
        cat: &Catalog,
        mysql: bool,
    ) -> Result<(), EngineError> {
        if let Err(refusal) = check_level(self.stmt, cols, cat, mysql, true) {
            let enclosing = core::iter::successors(self.outer, |l| l.outer);
            let with = enclosing.flat_map(|l| &l.stmt.ctes);
            return Err(self
                .engine
                .refused_first(self.stmt, (cols, true), cat, with, refusal));
        }
        subqueries::check(self.stmt, cat, mysql, Some(self))
    }
}
