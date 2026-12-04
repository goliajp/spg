//! A target row takes at most one MERGE action.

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
