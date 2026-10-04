//! Whether this process has seen a table column of an object-identifier
//! alias type (`regclass`, `regrole`, …). Such a cell keeps the name it was
//! written with and the engine names it again when it is read; until a
//! column of one exists there is nothing to name. Set and never cleared: a
//! column dropped since only costs that naming.

use core::sync::atomic::{AtomicBool, Ordering};

use crate::{Catalog, ColumnSchema, DataType};

static SEEN: AtomicBool = AtomicBool::new(false);

#[must_use]
pub fn reg_columns_seen() -> bool {
    SEEN.load(Ordering::Relaxed)
}

pub fn note_reg_type(ty: DataType) {
    if matches!(
        ty,
        DataType::RegClass
            | DataType::RegProc
            | DataType::RegType
            | DataType::Reg(_)
            | DataType::RegArray(_)
    ) {
        SEEN.store(true, Ordering::Relaxed);
    }
}

pub fn note_reg_columns(columns: &[ColumnSchema]) {
    for c in columns {
        note_reg_type(c.ty);
    }
}

impl Catalog {
    /// A table may be created: its name is free, and a reg* column of it
    /// is noted.
    pub(crate) fn admit_table(
        &self,
        schema: &crate::TableSchema,
    ) -> Result<(), crate::StorageError> {
        self.relation_name_free(&schema.name, true)?;
        note_reg_columns(&schema.columns);
        Ok(())
    }
}
