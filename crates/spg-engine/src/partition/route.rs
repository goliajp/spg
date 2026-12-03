//! The partition an INSERT into a partitioned table sends a row to, by the
//! values of all its key columns.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, PartitionBound, PartitionRole, Value};

use super::range_bounds::range_holds;
use super::{children_of_parent, hash_child_holds};
use crate::EngineError;

type Bounds = Vec<PartitionBound>;

/// Every child of a partitioned table with its bound, read once per statement.
pub(crate) struct Router {
    ranges: Vec<(String, Bounds, Bounds)>,
    lists: Vec<(String, Bounds)>,
    /// (name, modulus, remainder, placed by PostgreSQL's hash)
    hashes: Vec<(String, u32, u32, bool)>,
    default: Option<String>,
}

impl Router {
    pub(crate) fn new(cat: &Catalog, parent: &str) -> Self {
        let mut r = Self {
            ranges: Vec::new(),
            lists: Vec::new(),
            hashes: Vec::new(),
            default: None,
        };
        for name in children_of_parent(cat, parent) {
            match cat
                .get_by_key(&name)
                .and_then(|t| t.schema().partition_role.clone())
            {
                Some(PartitionRole::Range { lower, upper, .. }) => {
                    r.ranges.push((name, lower, upper));
                }
                Some(PartitionRole::List { values, .. }) => r.lists.push((name, values)),
                Some(PartitionRole::Hash {
                    modulus,
                    remainder,
                    pg_placed,
                    ..
                }) => r.hashes.push((name, modulus, remainder, pg_placed)),
                Some(PartitionRole::Default { .. }) => r.default = Some(name),
                _ => {}
            }
        }
        r
    }

    /// Whether the rows go by the constants they are written with, as 9.1
    /// placed them, and not by the values their key columns hold.
    pub(crate) fn places_as_written(&self) -> bool {
        self.hashes.iter().any(|(.., pg_placed)| !pg_placed)
    }

    /// The child holding a row whose key columns, in key order, are `keys`:
    /// the bounded one that holds it, else the DEFAULT one. A NULL key is
    /// held by no RANGE or LIST bound.
    pub(crate) fn target(&self, keys: &[Value<'_>]) -> Option<String> {
        let bounded = if let Some((n, ..)) =
            (self.ranges.iter()).find(|(_, lo, hi)| range_holds(lo, hi, keys))
        {
            Some(n)
        } else if let Some((n, _)) = (self.lists.iter()).find(|(_, values)| {
            values
                .iter()
                .any(|b| crate::partition::list_holds(b, &keys[0]))
        }) {
            Some(n)
        } else {
            (self.hashes.iter())
                .find(|(_, m, r, pg)| hash_child_holds(*pg, *m, *r, keys))
                .map(|(n, ..)| n)
        };
        bounded.or(self.default.as_ref()).cloned()
    }
}

/// PostgreSQL's 23514 for a row no partition of `parent` takes, naming
/// every key column and its value; a timestamptz written by `at`.
pub(crate) fn no_partition(
    parent: &str,
    cols: &[&spg_storage::ColumnSchema],
    keys: &[Value<'static>],
    at: crate::system_catalog::Instant,
) -> EngineError {
    let names: Vec<&str> = cols.iter().map(|c| c.name.as_str()).collect();
    let values: Vec<String> = (cols.iter().zip(keys))
        .map(|(c, k)| match k {
            Value::Timestamp(m) if c.ty == spg_storage::DataType::Timestamptz => at(*m),
            k => crate::constraints::format_failing_row(core::slice::from_ref(k)),
        })
        .collect();
    super::bound_spec::raised(
        "23514",
        format!(
            "no partition of relation \"{}\" found for row DETAIL: Partition key of the \
             failing row contains ({}) = ({}).",
            spg_sql::namespace::relname(parent),
            names.join(", "),
            values.join(", ")
        ),
    )
}
