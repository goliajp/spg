//! An INSERT's row as MySQL shows it to a BEFORE INSERT trigger: a column
//! the statement leaves out and the trigger sets needs no default and reads
//! NULL.

use alloc::borrow::Cow;
use alloc::string::String;

use spg_storage::{ColumnSchema, FunctionDef};

use super::LANGUAGE;

/// `columns` with each column the statement leaves out and a trigger of
/// MySQL's in `before` sets taking NULL. `named` are the columns the
/// statement names; without it its rows give the first `given`.
pub(crate) fn omittable<'a>(
    before: &[(FunctionDef, String, String)],
    (named, given): (Option<&[String]>, usize),
    columns: &'a [ColumnSchema],
) -> Cow<'a, [ColumnSchema]> {
    let mut out = Cow::Borrowed(columns);
    for (fd, ..) in before.iter().filter(|(fd, ..)| fd.language == LANGUAGE) {
        for set in super::assignments(fd).unwrap_or_default() {
            let same = |n: &String| n.eq_ignore_ascii_case(&set.column);
            let Some(at) = columns.iter().position(|c| same(&c.name)) else {
                continue;
            };
            let left_out = named.map_or(at >= given, |names| !names.iter().any(same));
            if !left_out || columns[at].auto_increment {
                continue;
            }
            let column = &mut out.to_mut()[at];
            column.nullable = true;
            if let Some(m) = column.mysql.as_mut() {
                m.no_default = false;
            }
        }
    }
    out
}
