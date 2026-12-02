//! A value an UPDATE assigns in a MySQL session, held to the rules an
//! INSERT is: strict MySQL refuses a value that does not fit in its own
//! words (`Data too long for column 's' at row 1`, 1264, 1366), a
//! non-strict session bends it to fit. UPDATE skipped both, so it answered
//! in PostgreSQL's words, or, for a BINARY / VARBINARY, stored a value
//! longer than the column.

use alloc::vec::Vec;

use spg_storage::{ColumnSchema, Value};

use crate::EngineError;

/// `v` for column `col` of the `row`-th row the UPDATE changes; what a
/// non-strict session bent goes to `warnings`.
pub(super) fn assign(
    v: Value<'static>,
    col: &ColumnSchema,
    row: usize,
    non_strict: bool,
    warnings: &mut Vec<crate::MysqlWarning>,
) -> Result<Value<'static>, EngineError> {
    let v = crate::conversions::mysql_bytes_for_column(v, col.ty, true);
    let v = crate::mysql_time::for_column(v, col, row, (true, non_strict), warnings)?;
    let mode = super::FitMode {
        mysql: true,
        non_strict,
        ignore: false,
    };
    super::mysql_strict_refuse(mode, &v, col, row, false)?;
    if !non_strict || v.is_null() {
        return Ok(v);
    }
    let bent = crate::conversions::mysql_ignore_fit(v.clone(), col);
    warnings.extend(crate::conversions::mysql_fit_warning(
        &v, &bent, col, row, false,
    ));
    Ok(bent)
}
