//! Which statements that answer rows the log keeps.

use spg_engine::{Engine, LOGGED_CALL_NEEDLES};

use crate::{sql_is_dmlish, sql_is_read_only};

/// Is `sql`, which just answered rows, logged: DML with RETURNING, a `WITH`
/// query that writes, a call whose effect has to survive a crash
/// (`nextval`), or a statement that called a function that writes? What
/// `set_config` set is not a call to log: the session's settings go into
/// the log beside the statements that run under them.
pub(crate) fn rows_are_logged(engine: &Engine, sql: &str) -> bool {
    let b = sql.as_bytes();
    sql_is_dmlish(sql)
        || engine.statement_ran_writing_call()
        || (b.contains(&b'(')
            && LOGGED_CALL_NEEDLES
                .iter()
                .filter(|n| **n != b"set_config(")
                .any(|n| b.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))))
}

/// Does the log keep `sql`, which just ran?
pub(crate) fn persistable(engine: &Engine, sql: &str) -> bool {
    !sql_is_read_only(sql) || rows_are_logged(engine, sql)
}
