//! A string MySQL reads as a number past its leading number (`'1x'`,
//! `'abc'`), as MySQL 9.7 answers it: in an INSERT, UPDATE or DELETE
//! under a strict `sql_mode` the statement fails with 1292 `Truncated
//! incorrect DOUBLE value: '1x'`; elsewhere, and under INSERT IGNORE, the
//! leading number is used and the statement warns 1292. Surrounding
//! spaces and an empty string are not truncation.
//! The truncation is noted where the string is read and raised by the
//! next caller that can fail, within the same statement.

#[cfg(feature = "std")]
extern crate std;

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Statement;

use crate::eval::EvalError;

#[cfg(feature = "std")]
std::thread_local! {
    /// 0: no MySQL statement; 1: warn; 2: raise.
    static MODE: core::cell::Cell<u8> = const { core::cell::Cell::new(0) };
    static PENDING: core::cell::RefCell<Option<(&'static str, String)>> = const { core::cell::RefCell::new(None) };
    static WARNED: core::cell::RefCell<Vec<crate::MysqlWarning>> = const { core::cell::RefCell::new(Vec::new()) };
    static ROW_BINDS: core::cell::RefCell<Vec<i64>> = const { core::cell::RefCell::new(Vec::new()) };
    /// The places of the statement's literals already read and warned of.
    static READ_AT: core::cell::RefCell<Vec<String>> = const { core::cell::RefCell::new(Vec::new()) };
    static ROW: core::cell::Cell<usize> = const { core::cell::Cell::new(1) };
}

/// While it lives, a truncated string answers as the statement makes it.
pub(crate) struct Entered(
    #[allow(dead_code)] u8,
    #[cfg(feature = "std")] Vec<i64>,
    #[cfg(feature = "std")] Vec<String>,
);

impl Drop for Entered {
    fn drop(&mut self) {
        #[cfg(feature = "std")]
        {
            MODE.with(|m| m.set(self.0));
            PENDING.with(|p| p.borrow_mut().take());
            ROW_BINDS.with(|seen| *seen.borrow_mut() = core::mem::take(&mut self.1));
            READ_AT.with(|read| *read.borrow_mut() = core::mem::take(&mut self.2));
        }
    }
}

/// [`Entered`] for `stmt` of `engine`'s session, when it speaks MySQL.
pub(crate) fn enter_for(engine: &crate::Engine, stmt: &Statement) -> Option<Entered> {
    let s = engine.sess();
    if !s.speaks_mysql {
        return None;
    }
    let inner = match stmt {
        Statement::Explain(e) => &e.inner,
        _ => stmt,
    };
    let writes = match inner {
        Statement::Insert(i) => !i.mysql_ignore,
        Statement::Update(u) => !u.mysql_ignore,
        Statement::Delete(d) => !d.mysql_ignore,
        _ => false,
    };
    let mode = if writes && s.mysql_strict { 2 } else { 1 };
    #[cfg(feature = "std")]
    {
        PENDING.with(|p| p.borrow_mut().take());
        let seen = ROW_BINDS.with(|seen| core::mem::take(&mut *seen.borrow_mut()));
        let read = READ_AT.with(|read| core::mem::take(&mut *read.borrow_mut()));
        Some(Entered(MODE.with(|m| m.replace(mode)), seen, read))
    }
    #[cfg(not(feature = "std"))]
    {
        let _ = mode;
        Some(Entered(0))
    }
}

/// While it lives, a MySQL trigger's body runs: what it cuts short is an
/// error under a strict `sql_mode`, whatever statement fires it, and what
/// it warns of is gone as it ends.
pub(crate) struct Body {
    #[cfg(feature = "std")]
    outer: (
        u8,
        Option<(&'static str, String)>,
        Vec<crate::MysqlWarning>,
        Vec<i64>,
    ),
}

impl Drop for Body {
    fn drop(&mut self) {
        #[cfg(feature = "std")]
        {
            MODE.with(|m| m.set(self.outer.0));
            PENDING.with(|p| *p.borrow_mut() = self.outer.1.take());
            WARNED.with(|w| *w.borrow_mut() = core::mem::take(&mut self.outer.2));
            ROW_BINDS.with(|seen| *seen.borrow_mut() = core::mem::take(&mut self.outer.3));
        }
    }
}

pub(crate) fn enter_body(strict: bool) -> Body {
    #[cfg(feature = "std")]
    return Body {
        outer: (
            MODE.with(|m| m.replace(if strict { 2 } else { 1 })),
            PENDING.with(|p| p.borrow_mut().take()),
            WARNED.with(|w| core::mem::take(&mut *w.borrow_mut())),
            ROW_BINDS.with(|seen| core::mem::take(&mut *seen.borrow_mut())),
        ),
    };
    #[cfg(not(feature = "std"))]
    {
        let _ = strict;
        Body {}
    }
}

/// `s` was read as a number past its leading one.
pub(crate) fn note(s: &str) {
    note_message(alloc::format!("Truncated incorrect DOUBLE value: '{s}'"));
}

/// `s` was read as a date or datetime and is none (the answer is NULL).
pub(crate) fn note_datetime(s: &str) {
    note_message(alloc::format!("Incorrect datetime value: '{s}'"));
}

pub(crate) fn note_date_row_binding(index: i64, value: &str) {
    note_row_binding_once(index, || note_datetime(value));
}

pub(crate) fn note_row_binding_once(index: i64, warn: impl FnOnce()) {
    #[cfg(feature = "std")]
    if MODE.with(core::cell::Cell::get) != 0 && !crate::mysql_div_zero::is_quiet() {
        let first_read = ROW_BINDS.with(|seen| {
            let mut seen = seen.borrow_mut();
            if seen.contains(&index) {
                return false;
            }
            seen.push(index);
            true
        });
        if first_read {
            warn();
        }
    }
    #[cfg(not(feature = "std"))]
    let _ = (index, warn);
}

/// Whether the statement reads the literal at `place` for the first time.
pub(crate) fn first_read_of(place: &str) -> bool {
    #[cfg(feature = "std")]
    return READ_AT.with(|read| {
        let mut read = read.borrow_mut();
        let first = !read.iter().any(|p| p == place);
        if first {
            read.push(String::from(place));
        }
        first
    });
    #[cfg(not(feature = "std"))]
    {
        let _ = place;
        true
    }
}

pub(crate) fn note_message(message: String) {
    // a BINARY column's padding, as MySQL prints it
    note_coded(1292, "22007", message.replace('\0', "\\x00"));
}

/// What a MySQL statement reads past, as warning `code` or, in a write
/// under a strict `sql_mode`, the error of SQLSTATE `state`.
pub(crate) fn note_coded(code: u16, state: &'static str, message: String) {
    #[cfg(feature = "std")]
    match MODE.with(core::cell::Cell::get) {
        2 => PENDING.with(|p| {
            p.borrow_mut().get_or_insert((state, message));
        }),
        1 if !crate::mysql_div_zero::is_quiet() => {
            record("Warning", code, message);
        }
        _ => {}
    }
    #[cfg(not(feature = "std"))]
    let _ = (code, state, message);
}

/// A warning of `code` a MySQL statement gives whatever its `sql_mode`.
pub(crate) fn note_warning(code: u16, message: &str) {
    #[cfg(feature = "std")]
    if MODE.with(core::cell::Cell::get) != 0 && !crate::mysql_div_zero::is_quiet() {
        record("Warning", code, String::from(message));
    }
    #[cfg(not(feature = "std"))]
    let _ = (code, message);
}

pub(crate) fn note_error(code: u16, message: &str) {
    #[cfg(feature = "std")]
    if MODE.with(core::cell::Cell::get) != 0 && !crate::mysql_div_zero::is_quiet() {
        record("Error", code, String::from(message));
    }
    #[cfg(not(feature = "std"))]
    let _ = (code, message);
}

pub(crate) fn note_terminal_error(code: u16, message: &str) {
    #[cfg(feature = "std")]
    if !WARNED.with(|warnings| {
        warnings
            .borrow()
            .last()
            .is_some_and(|w| w.level == "Error" && w.code == code && w.message == message)
    }) {
        note_error(code, message);
    }
    #[cfg(not(feature = "std"))]
    let _ = (code, message);
}

#[cfg(feature = "std")]
fn record(level: &'static str, code: u16, message: String) {
    WARNED.with(|w| {
        w.borrow_mut().push(crate::MysqlWarning {
            level,
            code,
            message,
        })
    });
}

pub(crate) fn row() -> usize {
    #[cfg(feature = "std")]
    return ROW.with(core::cell::Cell::get);
    #[cfg(not(feature = "std"))]
    1
}

pub(crate) struct RowNumber(#[allow(dead_code)] usize);

impl Drop for RowNumber {
    fn drop(&mut self) {
        #[cfg(feature = "std")]
        ROW.with(|row| row.set(self.0));
    }
}

pub(crate) fn at_row(number: usize) -> RowNumber {
    #[cfg(feature = "std")]
    return RowNumber(ROW.with(|row| row.replace(number)));
    #[cfg(not(feature = "std"))]
    {
        let _ = number;
        RowNumber(1)
    }
}

/// A warning a MySQL statement gives before it is dispatched, which is
/// when its diagnostics area is cleared; published with the others.
pub(crate) fn note_warning_before_dispatch(code: u16, message: String) {
    #[cfg(feature = "std")]
    record("Warning", code, message);
    #[cfg(not(feature = "std"))]
    let _ = (code, message);
}

/// The error for a truncation this statement noted, when it raises. One a
/// release before 9.2.0 logged raised none.
pub(crate) fn check() -> Result<(), EvalError> {
    #[cfg(feature = "std")]
    if let Some((state, message)) = PENDING.with(|p| p.borrow_mut().take())
        && !crate::replay_mode::older_release()
    {
        return Err(EvalError::Raised {
            sqlstate: alloc::borrow::Cow::Borrowed(state),
            message,
        });
    }
    Ok(())
}

/// Keep column conditions in the same stream as the value expressions.
pub(crate) fn append_assignment_conditions(warnings: &mut Vec<crate::MysqlWarning>) {
    #[cfg(feature = "std")]
    if !warnings.is_empty() {
        WARNED.with(|w| w.borrow_mut().append(warnings));
    }
    #[cfg(not(feature = "std"))]
    let _ = warnings;
}

pub(crate) fn take_warned() -> Vec<crate::MysqlWarning> {
    #[cfg(feature = "std")]
    return WARNED.with(|w| core::mem::take(&mut *w.borrow_mut()));
    #[cfg(not(feature = "std"))]
    Vec::new()
}

/// The statement's truncation warnings, into its diagnostics.
pub(crate) fn publish(engine: &mut crate::Engine) {
    #[cfg(feature = "std")]
    engine
        .sess_mut()
        .mysql_stmt_warnings
        .append(&mut take_warned());
    #[cfg(not(feature = "std"))]
    let _ = engine;
}
