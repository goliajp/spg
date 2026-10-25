//! SHOW INDEX's Cardinality.

use alloc::vec::Vec;

use spg_storage::{Row, Value};

/// MySQL's Cardinality for each key prefix: how many distinct values the
/// table's live rows hold over the first n key columns (MySQL estimates it;
/// this counts). An expression part counts as 0, as before.
pub(super) fn distinct_prefixes(
    t: &spg_storage::Table,
    idx: &crate::system_catalog::CatalogIndex,
) -> Vec<i64> {
    let live: Vec<&Row<'static>> = (t.rows().iter().enumerate())
        .filter(|(i, _)| !t.headers().get(*i).is_some_and(|h| h.is_deleted()))
        .map(|(_, r)| r)
        .collect();
    (1..=idx.columns.len())
        .map(|n| {
            if idx.part_expressions.iter().take(n).any(Option::is_some) {
                return 0;
            }
            let mut seen = hashbrown::HashSet::new();
            for r in &live {
                let key: Vec<Value<'static>> = (idx.columns[..n].iter())
                    .map(|&p| r.values.get(p).cloned().unwrap_or(Value::Null))
                    .collect();
                seen.insert(crate::aggregate::encode_canonical_key(&key));
            }
            i64::try_from(seen.len()).unwrap_or(i64::MAX)
        })
        .collect()
}
