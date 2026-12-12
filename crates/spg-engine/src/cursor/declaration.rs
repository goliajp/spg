//! What PostgreSQL 18.6 refuses of a `DECLARE CURSOR` before it runs, and
//! what `pg_cursors` lists of one that did.

use alloc::borrow::Cow;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{SelectStatement, Statement};
use spg_sql::cursor_option::CursorOption;
use spg_storage::{Row, Value};

use super::OpenCursor;
use crate::{Engine, EngineError};

/// What a PL/pgSQL block's savepoint keeps: the catalog, the names of the
/// cursors open, and where the settings changed outside a transaction stood.
pub(crate) type BlockSaved = (
    spg_storage::Catalog,
    alloc::collections::BTreeSet<String>,
    crate::routine_settings::LocalsMark,
);

pub(super) fn refused(sqlstate: &'static str, message: String) -> EngineError {
    EngineError::Raised {
        sqlstate: Cow::Borrowed(sqlstate),
        message,
    }
}

/// The name PostgreSQL gives the `n`th cursor it must name itself.
pub(crate) fn unnamed_portal(n: u64) -> String {
    format!("<unnamed portal {n}>")
}

pub(super) fn in_use(name: &str) -> EngineError {
    refused("42P03", format!("cursor \"{name}\" already in use"))
}

/// `Some(false)` for NO SCROLL, which a backward FETCH is refused from; a
/// cursor that locks its rows is one.
pub(super) fn scroll(options: &[CursorOption], query: &Statement) -> Option<bool> {
    let locks = matches!(query, Statement::Select(s) if s.locking.is_some());
    if locks || options.contains(&CursorOption::NoScroll) {
        return Some(false);
    }
    options.contains(&CursorOption::Scroll).then_some(true)
}

/// `pg_cursors` reports a DECLARE as the text it came in.
pub(crate) fn note_source(stmt: &mut Statement, text: Option<&str>) {
    if let (Statement::DeclareCursor { source, .. }, Some(text)) = (stmt, text) {
        *source = String::from(text);
    }
}

pub(super) fn check(
    options: &[CursorOption],
    hold: bool,
    query: &Statement,
) -> Result<(), EngineError> {
    let has = |o| options.contains(&o);
    if has(CursorOption::Scroll) && has(CursorOption::NoScroll) {
        return Err(refused(
            "42P11",
            String::from("cannot specify both SCROLL and NO SCROLL"),
        ));
    }
    if has(CursorOption::Asensitive) && has(CursorOption::Insensitive) {
        return Err(refused(
            "42P11",
            String::from("cannot specify both ASENSITIVE and INSENSITIVE"),
        ));
    }
    let Statement::Select(s) = query else {
        return Ok(());
    };
    if writes_in_with(s) {
        return Err(refused(
            "0A000",
            String::from("DECLARE CURSOR must not contain data-modifying statements in WITH"),
        ));
    }
    let Some(lock) = s.locking.as_deref() else {
        return Ok(());
    };
    let verb = crate::locks::lock_verb(lock.strength);
    for (asked, code, what, kind) in [
        (
            hold,
            "0A000",
            "CURSOR WITH HOLD ... {} is not supported",
            "Holdable",
        ),
        (
            has(CursorOption::Scroll),
            "0A000",
            "SCROLL CURSOR ... {} is not supported",
            "Scrollable",
        ),
        (
            has(CursorOption::Insensitive),
            "42P11",
            "INSENSITIVE CURSOR ... {} is not valid",
            "Insensitive",
        ),
    ] {
        if asked {
            let what = what.replace("{}", verb);
            return Err(refused(
                code,
                format!("DECLARE {what}\nDETAIL:  {kind} cursors must be READ ONLY."),
            ));
        }
    }
    Ok(())
}

fn writes_in_with(s: &SelectStatement) -> bool {
    s.ctes
        .iter()
        .any(|c| !matches!(c.body, spg_sql::ast::CteBody::Select(_)))
}

impl Engine {
    pub(crate) fn block_savepoint(&self) -> BlockSaved {
        let open = self.sess().cursors.keys().cloned().collect();
        let locals = crate::routine_settings::locals_mark();
        (self.active_catalog().clone(), open, locals)
    }

    pub(crate) fn roll_block_back(&mut self, (catalog, open, locals): BlockSaved) {
        self.put_catalog_back(catalog);
        self.roll_locals_back(locals);
        self.sess_mut().cursors.retain(|n, _| open.contains(n));
    }

    /// A statement that ran a routine is over: outside a block, the
    /// cursors the routine left open go with it.
    pub(crate) fn close_routine_cursors(&mut self) {
        if self.sess().routine_depth == 0 && self.own_open_tx().is_none() {
            self.sess_mut().cursors.retain(|_, c| c.hold);
        }
    }

    /// COMMIT boundary: non-HOLD cursors close; WITH HOLD ones become held
    /// (they now survive later ROLLBACKs too).
    pub(crate) fn cursors_on_commit(&mut self) {
        self.sess_mut().cursors.retain(|_, c| c.hold);
        for c in self.sess_mut().cursors.values_mut() {
            c.held = true;
        }
    }

    /// ROLLBACK boundary: everything created in the aborted transaction
    /// closes — only cursors already held by an earlier COMMIT survive.
    pub(crate) fn cursors_on_rollback(&mut self) {
        self.sess_mut().cursors.retain(|_, c| c.held);
    }

    /// The rows of `pg_cursor()`: this session's open cursors. SPG moves
    /// any cursor backward but one declared NO SCROLL.
    pub(crate) fn pg_cursor_rows(&self) -> Vec<Row<'static>> {
        let row = |(name, c): (&String, &OpenCursor)| {
            Row::new(alloc::vec![
                Value::text(name.clone()),
                Value::text(c.source.clone()),
                Value::Bool(c.hold),
                Value::Bool(c.binary),
                Value::Bool(c.scroll != Some(false)),
                c.created.map_or(Value::Null, Value::Timestamp),
            ])
        };
        self.sess().cursors.iter().map(row).collect()
    }
}
