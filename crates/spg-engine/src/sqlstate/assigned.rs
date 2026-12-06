//! The refusals of the columns a statement writes.

/// What PostgreSQL 18.6 reads in a SET list and does not support.
pub(super) fn unsupported(msg: &str) -> bool {
    msg.contains("source for a multiple-column UPDATE item must be")
        || msg.contains("cannot set an array element to DEFAULT")
        || msg.contains("cannot set a subfield to DEFAULT")
        || msg.contains("CREATE SCHEMA IF NOT EXISTS cannot include schema elements")
}

pub(super) fn sqlstate(msg: &str) -> Option<&'static str> {
    // an explicit value for a generated column
    if msg.contains("cannot insert a non-DEFAULT value into column")
        || msg.contains("can only be updated to DEFAULT")
    {
        return Some("428C9");
    }
    let shape = msg.contains("INSERT has more expressions than target columns")
        || msg.contains("INSERT has more target columns than expressions")
        || msg.contains("VALUES lists must all be the same length")
        || msg.contains("multiple assignments to same column");
    shape.then_some("42601")
}
