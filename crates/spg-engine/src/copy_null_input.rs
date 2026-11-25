//! The column whose domain refused a NULL a COPY FROM row gave it, which
//! PostgreSQL 18.6 names in the CONTEXT line (`column c: null input`).

use alloc::string::String;

use crate::{Engine, TxId};

impl Engine {
    /// The first of the row's columns that is NULL and whose domain refuses one.
    #[must_use]
    pub fn copy_null_refused(
        &self,
        tx_id: TxId,
        target: &crate::copy_from::CopyTarget,
        values: &[Option<String>],
    ) -> Option<String> {
        let cat = self.catalog_of_tx(tx_id);
        let table = cat.get_written(&target.table, target.qualified)?;
        let cols = &table.schema().columns;
        let named = |name: &String| cols.iter().find(|c| c.name.eq_ignore_ascii_case(name));
        (target.names.iter().zip(values))
            .filter(|(_, cell)| cell.is_none())
            .filter_map(|(name, _)| named(name))
            .find(|c| crate::ddl::domain_type::column_refuses_null(cat, c))
            .map(|c| c.name.clone())
    }
}
