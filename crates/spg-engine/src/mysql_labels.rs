//! A MySQL result's column labels, as the statement wrote them.

use spg_storage::ColumnSchema;

/// Each column of a MySQL SELECT's result relabelled as the statement
/// spells it, where it names the same column whatever the case: only the
/// case changes, never which name.
pub(crate) fn relabel(columns: &mut [ColumnSchema], sql: &str, dialect: spg_sql::lexer::Dialect) {
    let Some(labels) = spg_sql::mysql_labels::mysql_select_labels(sql, dialect) else {
        return;
    };
    if labels.len() != columns.len() {
        return;
    }
    for (column, label) in columns.iter_mut().zip(labels) {
        if let Some(l) = label
            && column.name.eq_ignore_ascii_case(&l)
        {
            column.name = l;
        }
    }
}
