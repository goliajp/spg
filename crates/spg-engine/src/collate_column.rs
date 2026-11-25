//! Whether a column may declare the collation it does.

use crate::collate::{is_collatable, not_collatable_error};

/// A column's declared collation, refused where its type takes none: an
/// enum's values are text here, and its type is still not collatable.
pub(crate) fn refuse_on_column(c: &spg_storage::ColumnSchema) -> Result<(), crate::EngineError> {
    if c.collation_name.is_none() {
        return Ok(());
    }
    if let Some(e) = &c.user_enum_type {
        return Err(not_collatable_error(spg_sql::namespace::bare_of(e)));
    }
    if is_collatable(&c.ty) {
        return Ok(());
    }
    let shown = crate::eval::pg_typeof_name_for_datatype(c.ty).unwrap_or("unknown");
    Err(not_collatable_error(shown))
}
