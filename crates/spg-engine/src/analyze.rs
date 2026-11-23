//! ANALYZE over one table: per-column `null_frac`, `n_distinct` and a
//! histogram, from a sample of at most `300 x default_statistics_target`
//! rows, as PostgreSQL 18 takes.
//!
//! It read every row and kept a copy of every value and of its text form,
//! so a table cost about twice its size to analyze: 97 MiB over a 38 MiB
//! table, measured while an automatic ANALYZE after a bulk insert
//! overlapped another statement. The sample is taken at a fixed stride,
//! so the same table gives the same statistics every time.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_storage::{DataType, StorageError, Value};

use crate::{Engine, EngineError, canonical_value_repr, sort_values_for_histogram, statistics};

/// PostgreSQL's default `default_statistics_target`.
const DEFAULT_STATISTICS_TARGET: usize = 100;

impl Engine {
    /// (Re-)populate the per-column stats of `table_name`, dropping its
    /// previous ones first so a column dropped since leaves nothing stale.
    /// `columns` are the only ones measured, the others keeping what they
    /// had; none names them all.
    pub(crate) fn analyze_one_table(
        &mut self,
        table_name: &str,
        columns: &[String],
    ) -> Result<(), EngineError> {
        let target = self
            .session_param("default_statistics_target")
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|t| *t > 0)
            .unwrap_or(DEFAULT_STATISTICS_TARGET);
        let sample_cap = 300 * target;
        // Computed under the catalog borrow, one column at a time from the
        // table's own rows: the sample is positions, not copies, so what
        // is held at once is one column's text forms.
        let computed: Option<Vec<(String, statistics::ColumnStats)>> = {
            let table = self
                .active_catalog()
                .get_by_key(table_name)
                .ok_or_else(|| {
                    EngineError::Storage(StorageError::TableNotFound {
                        name: table_name.to_string(),
                    })
                })?;
            // only rows no committed deletion has removed, as PostgreSQL
            // samples: deleted rows went into the histograms
            let headers = table.headers();
            let live: Vec<&spg_storage::Row<'static>> = table
                .rows()
                .iter()
                .enumerate()
                .filter(|(i, _)| {
                    headers
                        .get(*i)
                        .is_some_and(|h| h.xmax == spg_storage::row_header::XMAX_ALIVE)
                })
                .map(|(_, r)| r)
                .collect();
            let rows = &live;
            let row_count = rows.len();
            let stride = row_count.div_ceil(sample_cap).max(1);
            let sampled = row_count.div_ceil(stride);
            let mut out = Vec::new();
            for (col_pos, col_schema) in table.schema().columns.iter().enumerate() {
                // v6.2.0 — vector columns have their own stats shape.
                let left_out = !columns.is_empty() && !columns.contains(&col_schema.name);
                if left_out || matches!(col_schema.ty, DataType::Vector { .. }) {
                    continue;
                }
                let mut non_null_values: Vec<&Value<'static>> = Vec::with_capacity(sampled);
                let mut nulls = 0usize;
                for row in rows.iter().step_by(stride) {
                    match row.values.get(col_pos) {
                        Some(Value::Null) | None => nulls += 1,
                        Some(v) => non_null_values.push(v),
                    }
                }
                // Type-aware order, so the bounds follow the column's
                // natural order (`9` before `49`), not its text's.
                non_null_values.sort_by(|a, b| sort_values_for_histogram(a, b));
                let non_null: Vec<String> = non_null_values
                    .iter()
                    .map(|v| canonical_value_repr(v))
                    .collect();
                #[allow(clippy::cast_precision_loss)]
                let null_frac = if sampled == 0 {
                    0.0
                } else {
                    nulls as f32 / sampled as f32
                };
                #[allow(
                    clippy::cast_precision_loss,
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss
                )]
                let total_non_null = (row_count as f64 * f64::from(1.0 - null_frac)).round() as u64;
                out.push((
                    col_schema.name.clone(),
                    statistics::ColumnStats {
                        null_frac,
                        n_distinct: scaled_n_distinct(
                            &non_null,
                            total_non_null,
                            sampled < row_count,
                        ),
                        histogram_bounds: statistics::build_histogram(&non_null),
                        rows: row_count as u64,
                    },
                ));
            }
            // an empty table keeps the statistics it had
            (row_count > 0).then_some(out)
        };
        let Some(key) = statistics::stat_key(self.active_catalog(), table_name) else {
            return Ok(());
        };
        if columns.is_empty() {
            self.world.statistics.reset_modified(&key);
        }
        if let Some(computed) = computed {
            self.change_table_statistics(&key, |all| {
                if columns.is_empty() {
                    all.clear_table(&key);
                }
                for (column, stats) in computed {
                    all.set(key.clone(), column, stats);
                }
            });
        }
        // v6.7.0 — refresh the per-table cold_rows cache (the MAX count of
        // cold locators across the BTree indices), surfaced through
        // `spg_statistic.cold_row_count`.
        let cold_count = {
            let table = self
                .active_catalog()
                .get_by_key(table_name)
                .expect("table still present");
            table.count_cold_locators()
        };
        self.active_catalog_mut()
            .get_by_key_mut(table_name)
            .expect("table still present")
            .set_cold_row_count(cold_count);
        self.measure_analyzed(table_name);
        Ok(())
    }
}

impl Engine {
    /// The statistics key of the table a statement names.
    pub(crate) fn stats_key_named(&self, name: &str) -> Option<String> {
        let cat = self.active_catalog();
        let key = cat.get(name)?.schema().name.clone();
        statistics::stat_key(cat, &key)
    }

    /// A write changed `n` rows of table `name`, toward its next automatic
    /// ANALYZE.
    pub(crate) fn count_modified_rows(&mut self, name: &str, n: u64) {
        if let Some(key) = self.stats_key_named(name) {
            self.world.statistics.record_modifications(&key, n);
        }
    }

    /// What the last ANALYZE of table `table` found for `column`.
    #[must_use]
    pub fn column_statistics(&self, table: &str, column: &str) -> Option<&statistics::ColumnStats> {
        self.world
            .statistics
            .get(&self.stats_key_named(table)?, column)
    }
}

/// The distinct count of a column from its sorted sample. A complete scan
/// counts; a sample extrapolates the way PostgreSQL does (Haas and Stokes'
/// Duj1): a sample whose every value is distinct says the column is
/// unique, and otherwise `n·d / (n − f1 + f1·n / N)`, where `f1` counts the
/// values seen exactly once, bounded by what was seen and by `N`.
fn scaled_n_distinct(sorted: &[String], total_non_null: u64, sampled: bool) -> u64 {
    let seen = statistics::estimate_n_distinct(sorted);
    if !sampled || sorted.is_empty() {
        return seen;
    }
    let mut singletons = 0u64;
    let mut i = 0;
    while i < sorted.len() {
        let mut j = i + 1;
        while j < sorted.len() && sorted[j] == sorted[i] {
            j += 1;
        }
        if j - i == 1 {
            singletons += 1;
        }
        i = j;
    }
    let n = sorted.len() as u64;
    if singletons == n {
        return total_non_null;
    }
    #[allow(clippy::cast_precision_loss)]
    let (nf, df, f1, big_n) = (
        n as f64,
        seen as f64,
        singletons as f64,
        total_non_null as f64,
    );
    let estimate = nf * df / (nf - f1 + f1 * nf / big_n);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let estimate = estimate.round() as u64;
    estimate.clamp(seen, total_non_null.max(seen))
}

#[cfg(test)]
mod tests {
    use super::scaled_n_distinct;
    use alloc::string::{String, ToString};
    use alloc::vec::Vec;

    fn sorted(values: &[&str]) -> Vec<String> {
        let mut v: Vec<String> = values.iter().map(|s| s.to_string()).collect();
        v.sort();
        v
    }

    #[test]
    fn a_complete_scan_counts() {
        assert_eq!(scaled_n_distinct(&sorted(&["a", "a", "b"]), 3, false), 2);
    }

    #[test]
    fn a_sample_of_distinct_values_says_the_column_is_unique() {
        assert_eq!(
            scaled_n_distinct(&sorted(&["a", "b", "c", "d"]), 1_000, true),
            1_000
        );
    }

    #[test]
    fn a_sample_with_repeats_extrapolates_within_bounds() {
        // n = 6, d = 4, f1 = 2 (c, d), N = 600:
        // 6·4 / (6 − 2 + 2·6/600) = 24 / 4.02 ≈ 5.97 → 6.
        let s = sorted(&["a", "a", "b", "b", "c", "d"]);
        assert_eq!(scaled_n_distinct(&s, 600, true), 6);
        // Every value repeated: nothing suggests more than was seen.
        let s = sorted(&["a", "a", "b", "b"]);
        assert_eq!(scaled_n_distinct(&s, 10_000, true), 2);
    }
}
