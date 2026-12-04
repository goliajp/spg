//! A target row takes at most one MERGE action, and only as the statement
//! found it.

use alloc::collections::BTreeSet;

use crate::EngineError;

/// A target row may take one UPDATE or DELETE action per statement.
pub(in crate::dml) fn first_touch(
    acted: &mut BTreeSet<usize>,
    pos: usize,
) -> Result<(), EngineError> {
    if acted.insert(pos) {
        return Ok(());
    }
    Err(EngineError::Unsupported(
        "MERGE command cannot affect row a second time\nHINT:  Ensure that not more than one \
         source row matches any one target row."
            .into(),
    ))
}

/// A row an earlier row's triggers updated or deleted carries this
/// statement's version, which no action of the statement itself left there
/// ([`first_touch`]); acting on it again would revive or fork it, so
/// PostgreSQL fails the statement. `has_before`: the action fires BEFORE
/// row triggers, which meet the row first.
pub(super) fn unmodified_by_triggers(
    table: &spg_storage::Table,
    pos: usize,
    own: u64,
    has_before: bool,
) -> Result<(), EngineError> {
    if table.headers().get(pos).is_none_or(|h| h.xmax != own) {
        return Ok(());
    }
    let what = if has_before {
        "updated"
    } else {
        "updated or deleted"
    };
    Err(EngineError::Raised {
        sqlstate: alloc::borrow::Cow::Borrowed("27000"),
        message: alloc::format!(
            "tuple to be {what} was already modified by an operation triggered by the current \
             command\nHINT:  Consider using an AFTER trigger instead of a BEFORE trigger to \
             propagate changes to other rows."
        ),
    })
}
