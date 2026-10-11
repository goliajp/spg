//! A derived table's columns may share a name, `(SELECT 1, 2)` both
//! `?column?`, and its rows are read back by name: `*` over it took the
//! first column twice. Each repeat gets a name of its own while the rows
//! are read, and is shown under the name it was given.

use spg_storage::ColumnSchema;

const MARK: char = '\u{1}';

/// The last of a name keeps it: what reads the trailing columns by name
/// (the system columns a scan appends) still finds them.
pub(crate) fn make_unique(cols: &mut [ColumnSchema]) {
    for i in 0..cols.len() {
        if cols[i + 1..].iter().any(|c| c.name == cols[i].name) {
            cols[i].name = alloc::format!("{}{MARK}{i}", cols[i].name);
        }
    }
}

/// The name a column was given, without what kept it apart.
pub(crate) fn shown(name: &str) -> &str {
    name.split(MARK).next().unwrap_or(name)
}
