//! A part of a MySQL unique key that is a column's prefix, `UNIQUE (s(20))`.
//! It is kept as the expression `left(s, 20)`, and two of them are the same
//! key when the column's collation says so: under `utf8mb4_0900_ai_ci`,
//! MySQL 9.7.2 refuses 'FOO' after 'Foo'.

use alloc::vec::Vec;

use hashbrown::HashMap;
use spg_storage::row_header::RowId;
use spg_storage::snapshot::Snapshot;
use spg_storage::{Catalog, Collation, Index, Table, TableSchema, TxWriteSet, Value};

use super::{
    KeyerPart, UniqueIndexKeyer, enforce_unique_index_inserts, enforce_unique_index_inserts_of,
};
use crate::EngineError;

/// Whether keys are compared as release 9.1.0 compared them: a log it left
/// holds the rows it took. It read a prefix by its bytes, and asked the
/// B-tree for a folded leading part, which the tree holds unfolded.
fn as_910() -> bool {
    crate::replay_mode::older_release()
}

/// The column whose collation folds key part `k`, when the part is a prefix
/// and the collation folds.
pub(super) fn folded_column(idx: &Index, k: usize, schema: &TableSchema) -> Option<usize> {
    if as_910() {
        return None;
    }
    idx.part_prefix(k)?;
    let at = match k {
        0 => idx.column_position,
        _ => idx.extra_column_positions[k - 1],
    };
    let folds = schema.columns.get(at)?.collation == Collation::CaseInsensitive;
    folds.then_some(at)
}

/// Whether `idx` reads the columns of its key and no other: it has no
/// predicate, and each expression in it is a column's prefix.
pub(super) fn reads_key_columns_only(idx: &Index) -> bool {
    if as_910() {
        return idx.expression.is_none() && idx.partial_predicate.is_none();
    }
    let plain = |k| idx.part_expression(k).is_none() || idx.part_prefix(k).is_some();
    idx.partial_predicate.is_none() && (0..=idx.extra_column_positions.len()).all(plain)
}

impl UniqueIndexKeyer<'_> {
    /// Whether the leading part of the key is not what the index's B-tree
    /// holds, which is the part unfolded.
    pub(super) fn leads_folded(&self) -> bool {
        if as_910() {
            return false;
        }
        let folded = match self.parts.first() {
            Some(KeyerPart::Column(p)) => Some(*p),
            Some(KeyerPart::Expression(_, _, folded)) => *folded,
            None => None,
        };
        folded.is_some_and(|p| self.schema.columns[p].collation == Collation::CaseInsensitive)
    }

    /// Whether the index's B-tree can be asked for the leading part of a key
    /// of several.
    pub(super) fn leads_as_stored(&self) -> bool {
        self.parts.len() > 1 && !self.leads_folded()
    }
}

/// The rows a transaction wrote to a table: its write set there, and the
/// (old, new) ids of the rows its UPDATEs replaced.
pub(crate) struct WrittenRows<'a> {
    pub(crate) set: &'a TxWriteSet,
    pub(crate) pairs: &'a [(RowId, RowId)],
}

impl WrittenRows<'_> {
    /// The written rows whose key in `idx` is not that of the row they
    /// replaced. 9.1.0 compared a prefix by its bytes, so a table may hold
    /// two rows the collation takes for one, and either can still change.
    fn with_a_new_key(
        &self,
        (cat, table): (&Catalog, &Table),
        idx: &Index,
        mysql: bool,
    ) -> Result<Vec<Vec<Value<'static>>>, EngineError> {
        let keyer = UniqueIndexKeyer::new(idx, table.schema(), mysql)?.calling(Some(cat));
        let gone: HashMap<RowId, u32> = self.set.tombstoned.iter().copied().collect();
        let before: HashMap<RowId, RowId> = self.pairs.iter().map(|(o, n)| (*n, *o)).collect();
        let mut out = Vec::new();
        for (rid, row) in &self.set.inserted {
            if gone.contains_key(rid) {
                continue;
            }
            let mut first = *rid;
            while let Some(old) = before.get(&first) {
                first = *old;
            }
            let replaced = gone.get(&first);
            let kept = match replaced.and_then(|hint| table.row_of_rowid(first, *hint)) {
                Some(old) => keyer.claimed_key(&old.values)? == keyer.claimed_key(&row.values)?,
                None => false,
            };
            if !kept {
                out.push(row.values.clone());
            }
        }
        Ok(out)
    }
}

/// [`super::enforce_unique_index_inserts`] for `rows`, those of `written`
/// the transaction kept, as they join what others committed. A log's
/// changes come without the rows they replaced, and were committed.
pub(crate) fn enforce_unique_index_merge(
    cat: &Catalog,
    table_name: &str,
    rows: &[Vec<Value<'static>>],
    written: &WrittenRows<'_>,
    mysql: bool,
    live: &Snapshot,
) -> Result<(), EngineError> {
    if as_910() {
        return enforce_unique_index_inserts(cat, table_name, rows, mysql, live);
    }
    let Some(table) = cat.get_by_key(table_name) else {
        return Ok(());
    };
    let folds = |idx: &Index| {
        (0..=idx.extra_column_positions.len())
            .any(|k| folded_column(idx, k, table.schema()).is_some())
    };
    for idx in table.indices().iter().filter(|i| i.is_unique) {
        let only = Some(idx.name.as_str());
        if folds(idx) {
            if crate::replay_mode::active() {
                continue;
            }
            let rows = written.with_a_new_key((cat, table), idx, mysql)?;
            enforce_unique_index_inserts_of(cat, table_name, &rows, mysql, live, only)?;
        } else {
            enforce_unique_index_inserts_of(cat, table_name, rows, mysql, live, only)?;
        }
    }
    Ok(())
}
