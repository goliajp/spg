//! SHOW INDEX's Cardinality.

use alloc::vec::Vec;

use spg_storage::{Row, Value};

/// MySQL's Cardinality for each key prefix: how many distinct values the
/// table's live rows hold over the first n key columns (MySQL estimates it;
/// this counts), a prefixed part over its first characters. An expression
/// part counts as 0, as before.
pub(super) fn distinct_prefixes(
    t: &spg_storage::Table,
    idx: &crate::system_catalog::CatalogIndex,
) -> Vec<i64> {
    let live: Vec<&Row<'static>> = (t.rows().iter().enumerate())
        .filter(|(i, _)| !t.headers().get(*i).is_some_and(|h| h.is_deleted()))
        .map(|(_, r)| r)
        .collect();
    let stored = t.indices().iter().find(|i| i.name == idx.name);
    let prefix = |k: usize| stored.and_then(|i| i.part_prefix(k));
    (1..=idx.columns.len())
        .map(|n| {
            // a prefixed part is keyed on `left(col, n)`, which is no expression of the user's
            if (idx.part_expressions.iter().take(n).enumerate())
                .any(|(k, e)| e.is_some() && prefix(k).is_none())
            {
                return 0;
            }
            let mut seen = hashbrown::HashSet::new();
            for r in &live {
                let key: Vec<Value<'static>> = (idx.columns[..n].iter().enumerate())
                    .map(|(k, &p)| cut(r.values.get(p).cloned().unwrap_or(Value::Null), prefix(k)))
                    .collect();
                seen.insert(crate::aggregate::encode_canonical_key(&key));
            }
            i64::try_from(seen.len()).unwrap_or(i64::MAX)
        })
        .collect()
}

/// The first `n` characters of a string (bytes of a binary string).
fn cut(v: Value<'static>, n: Option<u32>) -> Value<'static> {
    let Some(n) = n.map(|n| n as usize) else {
        return v;
    };
    match v {
        Value::Text(s) => Value::text(s.chars().take(n).collect::<alloc::string::String>()),
        Value::Bytes(b) => Value::Bytes(alloc::borrow::Cow::Owned(
            b.iter().take(n).copied().collect(),
        )),
        other => other,
    }
}
