//! `pg_class.relpages` / `reltuples` as PostgreSQL keeps them: measured by
//! ANALYZE, VACUUM and index builds, reset by TRUNCATE, and otherwise left
//! alone however many rows come and go.
//!
//! PostgreSQL writes a measurement in place rather than as part of the
//! statement's transaction, so it stands even when that transaction rolls
//! back (measured on 18.6: `BEGIN; ANALYZE r; ROLLBACK;` and the same with
//! `CREATE INDEX` both leave `r`'s count in place).

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, DataType, IndexKind, OidClass, PartitionRole, RelSize, Table, Value};

use crate::Engine;
use crate::system_catalog::indexes::{CatalogIndex, estimated_index_names};

impl Engine {
    /// Give each new index what its build counted, and its table the rows
    /// the build saw; forget the estimates of indexes that are gone.
    pub(crate) fn sync_index_estimates(&mut self) {
        let wanted = estimated_index_names(self.active_catalog());
        for key in self.active_catalog().table_names() {
            let names: &[String] = wanted.get(&key).map_or(&[], Vec::as_slice);
            let Some(t) = self.active_catalog().get_by_key(&key) else {
                continue;
            };
            let have = &t.estimates().indexes;
            let built: Vec<(String, RelSize)> = names
                .iter()
                .filter(|n| !have.contains_key(*n))
                .map(|n| (n.clone(), index_size(t, n, true)))
                .collect();
            let gone = have.keys().any(|n| !names.contains(n));
            if built.is_empty() && !gone {
                continue;
            }
            let heap = (!built.is_empty() && !is_parent(t)).then(|| heap_after_build(t));
            if let Some(t) = self.active_catalog_mut().get_by_key_mut(&key) {
                let e = t.estimates_mut();
                e.indexes.retain(|n, _| names.contains(n));
                e.indexes.extend(built);
            }
            if let Some(heap) = heap {
                self.measure_in_place(&key, Some(heap), &[]);
            }
        }
    }

    /// What ANALYZE measured. A partitioned table holds nothing itself; it
    /// counts its partitions' rows and has no pages to count.
    pub(crate) fn measure_analyzed(&mut self, key: &str) {
        let cat = self.active_catalog();
        let Some(t) = cat.get_by_key(key) else {
            return;
        };
        let (heap, indexes) = if is_parent(t) {
            let rows: u64 = crate::partition::children_of_parent(cat, key)
                .iter()
                .filter_map(|k| cat.get_by_key(k))
                .map(Table::live_row_count)
                .sum();
            let heap = RelSize {
                pages: -1,
                tuples: rows as f32,
            };
            (heap, Vec::new())
        } else {
            (t.measured_heap_size(), all_indexes(t, false))
        };
        self.measure_in_place(key, Some(heap), &indexes);
    }

    /// Every index of the table built again — REINDEX, REFRESH, a rewriting
    /// ALTER, CLUSTER, VACUUM FULL — or only `only_index`. `heap_always`
    /// for the two that rewrite the table itself, which measure it even
    /// with no index to build.
    pub(crate) fn measure_rebuilt(
        &mut self,
        key: &str,
        only_index: Option<&str>,
        heap_always: bool,
    ) {
        let Some(t) = self.active_catalog().get_by_key(key) else {
            return;
        };
        if is_parent(t) {
            return;
        }
        let indexes: Vec<(String, RelSize)> = all_indexes(t, true)
            .into_iter()
            .filter(|(n, _)| only_index.is_none_or(|i| i == n))
            .collect();
        let heap = if heap_always {
            Some(t.measured_heap_size())
        } else {
            (!indexes.is_empty()).then(|| heap_after_build(t))
        };
        self.measure_in_place(key, heap, &indexes);
    }

    /// TRUNCATE: nothing measured any more. Part of the transaction, as the
    /// emptying itself is.
    pub(crate) fn forget_measurements(&mut self, key: &str) {
        let Some(t) = self.active_catalog_mut().get_by_key_mut(key) else {
            return;
        };
        let brin: Vec<(String, i32)> = t
            .indices()
            .iter()
            .filter(|i| matches!(i.kind, IndexKind::Brin { .. }))
            .map(|i| (i.name.clone(), Table::index_pages(i)))
            .collect();
        let pages = t.heap_pages();
        let e = t.estimates_mut();
        e.heap = RelSize {
            pages,
            tuples: -1.0,
        };
        for (name, size) in &mut e.indexes {
            // a BRIN index is summarized again as it is emptied: one range
            *size = match brin.iter().find(|(n, _)| n == name) {
                Some((_, pages)) => RelSize {
                    pages: *pages,
                    tuples: 1.0,
                },
                None => RelSize::UNMEASURED,
            };
        }
    }

    /// Write a measurement to the table this statement sees and, when that
    /// is a transaction's own copy, to the committed table it copied.
    fn measure_in_place(
        &mut self,
        key: &str,
        heap: Option<RelSize>,
        indexes: &[(String, RelSize)],
    ) {
        let apply = |t: &mut Table, all: bool| {
            let e = t.estimates_mut();
            if let Some(h) = heap {
                e.heap = h;
            }
            for (name, size) in indexes {
                if all || e.indexes.contains_key(name) {
                    e.indexes.insert(name.clone(), *size);
                }
            }
        };
        if let Some(t) = self.active_catalog_mut().get_by_key_mut(key) {
            apply(t, true);
        }
        let own_copy = self
            .current_tx
            .and_then(|tx| self.tx_catalogs.get(&tx))
            .is_some_and(|st| !st.in_place);
        if !own_copy {
            return;
        }
        let this = self.active_catalog().oid_of(OidClass::Table, key);
        if this.is_none() || this != self.world.catalog.oid_of(OidClass::Table, key) {
            return;
        }
        if let Some(t) = self.world.catalog.get_by_key_mut(key) {
            apply(t, false);
        }
    }
}

/// VACUUM measured `t`, and its indexes when it removed rows from them: an
/// index VACUUM had nothing to clean keeps its old figure, as in
/// PostgreSQL.
pub(crate) fn measure_vacuumed(t: &mut Table, removed_rows: bool) {
    if is_parent(t) {
        return;
    }
    let heap = t.measured_heap_size();
    let indexes = if removed_rows {
        all_indexes(t, false)
    } else {
        Vec::new()
    };
    let e = t.estimates_mut();
    e.heap = heap;
    e.indexes.extend(indexes);
}

/// After a VACUUM of every table in `cat`.
pub(crate) fn measure_all_vacuumed(cat: &mut Catalog, report: &spg_storage::vacuum::VacuumReport) {
    for key in cat.table_names() {
        let removed = report.per_table.iter().any(|(k, _)| *k == key);
        if let Some(t) = cat.get_by_key_mut(&key) {
            measure_vacuumed(t, removed);
        }
    }
}

/// Measure the indexes of a database read from an image that kept no
/// estimates for them.
pub(crate) fn measure_unmeasured_indexes(cat: &mut Catalog) {
    let wanted = estimated_index_names(cat);
    for (key, names) in wanted {
        let Some(t) = cat.get_by_key(&key) else {
            continue;
        };
        let missing: Vec<(String, RelSize)> = names
            .iter()
            .filter(|n| !t.estimates().indexes.contains_key(*n))
            .map(|n| (n.clone(), index_size(t, n, false)))
            .collect();
        if missing.is_empty() {
            continue;
        }
        if let Some(t) = cat.get_by_key_mut(&key) {
            t.estimates_mut().indexes.extend(missing);
        }
    }
}

/// A table and every partition under it, partitions first: ANALYZE of a
/// partitioned table analyzes them too, and its count adds up theirs.
pub(crate) fn partitions_first(cat: &Catalog, key: String) -> Vec<String> {
    let mut out = Vec::new();
    for kid in crate::partition::children_of_parent(cat, &key) {
        out.extend(partitions_first(cat, kid));
    }
    out.push(key);
    out
}

/// Whether changing a column's type writes the table out again. Measured on
/// PostgreSQL 18.6: widening a `varchar`, or making one `text`, keeps the
/// rows as they are; anything that converts or checks a value rewrites.
pub(crate) fn type_change_rewrites(old: DataType, new: DataType) -> bool {
    match (old, new) {
        (DataType::Varchar(_) | DataType::Text, DataType::Text) => false,
        (DataType::Varchar(n), DataType::Varchar(m)) => m < n,
        _ => old != new,
    }
}

/// What `pg_class` reports for an index. A partitioned table's
/// declaration is never measured.
pub(crate) fn index_estimate(cat: &Catalog, ci: &CatalogIndex) -> RelSize {
    if ci.only {
        return RelSize {
            pages: 0,
            tuples: 0.0,
        };
    }
    cat.get_by_key(&ci.table)
        .and_then(|t| t.estimates().indexes.get(&ci.key_name).copied())
        .expect("every index is measured by the statement that makes it")
}

fn is_parent(t: &Table) -> bool {
    matches!(
        t.schema().partition_role,
        Some(PartitionRole::Parent { .. })
    )
}

fn all_indexes(t: &Table, built: bool) -> Vec<(String, RelSize)> {
    t.estimates()
        .indexes
        .keys()
        .map(|n| (n.clone(), index_size(t, n, built)))
        .collect()
}

/// The size of `t`'s index `name`, as a build counts it or as ANALYZE and
/// VACUUM do. A partial index covers the rows its predicate admits; one
/// with no storage of its own is a constraint's, over every row; and a
/// partitioned table's own indexes hold nothing.
fn index_size(t: &Table, name: &str, built: bool) -> RelSize {
    if is_parent(t) {
        return RelSize {
            pages: 0,
            tuples: 0.0,
        };
    }
    let live = t.live_row_count() as f32;
    let Some(idx) = t.indices().iter().find(|i| i.name == name) else {
        return RelSize {
            pages: 1,
            tuples: live,
        };
    };
    let pages = Table::index_pages(idx);
    match &idx.partial_predicate {
        Some(pred) => RelSize {
            pages,
            tuples: rows_admitted(t, pred) as f32,
        },
        None if built => t.built_index_size(idx),
        None => RelSize {
            pages,
            tuples: live,
        },
    }
}

/// Live rows of `t` for which `pred` is true.
fn rows_admitted(t: &Table, pred: &str) -> u64 {
    let expr = spg_sql::parser::parse_expression(pred).expect("a stored index predicate parses");
    let ctx = crate::eval::EvalContext::new(&t.schema().columns, None);
    let headers = t.headers();
    let mut n = 0;
    for (i, row) in t.rows().iter().enumerate() {
        let live = headers
            .get(i)
            .is_some_and(|h| h.xmax == spg_storage::row_header::XMAX_ALIVE);
        if live
            && matches!(
                crate::eval::eval_expr(&expr, row, &ctx),
                Ok(Value::Bool(true))
            )
        {
            n += 1;
        }
    }
    n
}

/// A build measures the table it read, except that an empty table nothing
/// has measured stays unmeasured.
fn heap_after_build(t: &Table) -> RelSize {
    if t.live_row_count() == 0 && t.estimates().heap.tuples < 0.0 {
        return RelSize {
            pages: t.heap_pages(),
            tuples: -1.0,
        };
    }
    t.measured_heap_size()
}
