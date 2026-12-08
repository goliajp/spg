//! Sort keys and heap entries for a streamed join with LIMIT.
use alloc::vec::Vec;

use spg_sql::ast::{OrderBy, SelectStatement};
use spg_storage::Row;

use crate::EngineError;
use crate::collate::Collated;
use crate::eval::EvalContext;
use crate::orderby::{self, OrderKey};

pub(super) struct TopNSort<'a> {
    order: &'a [OrderBy],
    descs: Vec<bool>,
    collations: Vec<Option<Collated>>,
}

impl<'a> TopNSort<'a> {
    pub(super) fn new(stmt: &'a SelectStatement, ctx: &EvalContext<'_>) -> Self {
        Self {
            order: &stmt.order_by,
            descs: stmt.order_by.iter().map(|term| term.desc).collect(),
            collations: orderby::mysql_join::source_collations(stmt, &stmt.order_by, ctx, true),
        }
    }

    pub(super) fn entry(
        &self,
        row: Row<'static>,
        ctx: &EvalContext<'_>,
        seq: u64,
    ) -> Result<TopNEntry<'_>, EngineError> {
        let mut keys = Vec::with_capacity(self.order.len());
        orderby::build_order_keys_bound(self.order, &[], &self.collations, &row, ctx, &mut keys)?;
        Ok(TopNEntry {
            keys,
            sort: self,
            seq,
            row,
        })
    }
}

/// The max-heap evicts the worst key first. Sequence breaks ties in scan order.
pub(super) struct TopNEntry<'a> {
    keys: Vec<OrderKey>,
    sort: &'a TopNSort<'a>,
    seq: u64,
    pub(super) row: Row<'static>,
}

impl PartialEq for TopNEntry<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == core::cmp::Ordering::Equal
    }
}
impl Eq for TopNEntry<'_> {}
impl PartialOrd for TopNEntry<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for TopNEntry<'_> {
    fn cmp(&self, other: &Self) -> core::cmp::Ordering {
        orderby::cmp_multi_key_in(
            &self.keys,
            &other.keys,
            &self.sort.descs,
            &self.sort.collations,
        )
        .then(self.seq.cmp(&other.seq))
    }
}
