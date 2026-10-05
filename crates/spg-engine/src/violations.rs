//! The table a constraint violation is reported on: the statement's
//! target as the catalog keys it, wherever the search path found it.

use alloc::string::String;

use crate::{Engine, EngineError};

impl Engine {
    pub(crate) fn target_key(&self, written: &str, qualified: bool) -> String {
        self.active_catalog()
            .get_written(written, qualified)
            .map_or_else(|| String::from(written), |t| t.schema().name.clone())
    }
}

impl EngineError {
    /// A constraint violation (class 23) reported on table `key`, unless
    /// it already names its table.
    #[must_use]
    pub fn on_table(self, key: &str) -> Self {
        if matches!(self, Self::OnTable { .. })
            || !crate::sqlstate::error_to_wire(&self).0.starts_with("23")
        {
            return self;
        }
        Self::OnTable {
            table: String::from(key),
            inner: alloc::boxed::Box::new(self),
        }
    }

    /// The error a wrapper carries, all wrappers taken off.
    #[must_use]
    pub fn innermost(&self) -> &Self {
        match self {
            Self::At { inner, .. } | Self::Located { inner, .. } | Self::OnTable { inner, .. } => {
                inner.innermost()
            }
            other => other,
        }
    }
}

/// The columns and the values of a key two rows of a new unique index
/// share, as PostgreSQL's `Key (a)=(1) is duplicated.` shows them: an
/// expression index shows its expression.
pub(crate) fn duplicated_key(
    idx: &spg_storage::Index,
    schema: &spg_storage::TableSchema,
    row: &spg_storage::Row<'_>,
    positions: &[usize],
) -> (String, String) {
    let cols = match &idx.expression {
        Some(x) => alloc::format!("({x})"),
        None => positions
            .iter()
            .filter_map(|&p| schema.columns.get(p).map(|c| c.name.as_str()))
            .collect::<alloc::vec::Vec<_>>()
            .join(", "),
    };
    let vals = positions
        .iter()
        .map(|&p| {
            row.values
                .get(p)
                .map_or_else(|| "null".into(), crate::eval::value_to_text)
        })
        .collect::<alloc::vec::Vec<_>>()
        .join(", ");
    (cols, vals)
}
