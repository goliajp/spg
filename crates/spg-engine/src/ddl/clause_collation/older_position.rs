//! A log a release before 9.2.0 wrote, where a user has a set-returning
//! function named `position`: that release ran the function for some calls
//! written `position(a, b)` and the built-in for others, so a log that
//! holds both the function and such a call is not replayed as either.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_sql::ast::{FunctionReturn, Statement};
use spg_sql::parser::ParseError;

use crate::Engine;

const REMEDY: &str = "After a CHECKPOINT on that release, opening the database here names each \
     such object with the statement to run there";

impl Engine {
    /// `stmt`, which the log holds, with `calls` calls of `position` written
    /// with a comma.
    pub(crate) fn refuse_two_positions(
        &self,
        stmt: &Statement,
        calls: usize,
    ) -> Result<(), ParseError> {
        let cat = self.active_catalog();
        if calls > 0 {
            cat.note_older_position_call();
        }
        let message = if creates_set_returning_position(stmt) {
            let called = cat.older_position_calls();
            if called.is_empty() {
                return Ok(());
            }
            let named: Vec<String> = (called.iter())
                .map(|(object, statement)| format!("\n{object}: {statement}"))
                .collect();
            format!(
                "it creates a set-returning function position, and these objects call position \
                 with a comma, which the release that wrote them may run as that function or as \
                 the built-in. {REMEDY}. The statements that make them call the built-in:{}",
                named.concat()
            )
        } else if calls > 0 && cat.has_set_returning_position() {
            format!(
                "it calls position with a comma, and the database has a set-returning function \
                 of that name, which the release that wrote it runs for some of these calls. \
                 {REMEDY}. The statement as it calls the built-in: {}",
                replacing(stmt)
            )
        } else {
            return Ok(());
        };
        Err(refused(message))
    }

    /// What [`crate::triggers::Trace::two_positions`] is for a routine.
    pub(crate) fn position_refusal(
        &self,
    ) -> impl Fn(&Statement, usize) -> Result<(), ParseError> + '_ {
        move |stmt, calls| self.refuse_executed_position(stmt, calls)
    }

    /// `stmt`, which a routine that release stored hands to EXECUTE.
    pub(crate) fn refuse_executed_position(
        &self,
        stmt: &Statement,
        calls: usize,
    ) -> Result<(), ParseError> {
        if crate::replay_mode::older_release() {
            return self.refuse_two_positions(stmt, calls);
        }
        if calls == 0 || !self.active_catalog().has_set_returning_position() {
            return Ok(());
        }
        Err(refused(format!(
            "a routine a release before 9.2.0 stored executes a text that calls position with a \
             comma, and the database has a set-returning function of that name, which that \
             release ran for some of these calls. Have the routine execute the call written as \
             POSITION(x IN y) for the built-in: {stmt}"
        )))
    }
}

fn refused(message: String) -> ParseError {
    ParseError {
        message,
        token_pos: 0,
        body_pos: None,
    }
}

fn creates_set_returning_position(stmt: &Statement) -> bool {
    let Statement::CreateFunction(f) = stmt else {
        return false;
    };
    let returns = match &f.returns {
        FunctionReturn::Other(r) => r.as_str(),
        _ => "",
    };
    spg_storage::is_set_returning_position(&f.name, returns)
}

/// `stmt` in the form that takes the place of what it created.
fn replacing(stmt: &Statement) -> String {
    let mut stmt = stmt.clone();
    match &mut stmt {
        Statement::CreateFunction(f) => f.or_replace = true,
        Statement::CreateView(v) => v.or_replace = true,
        _ => {}
    }
    stmt.to_string()
}
