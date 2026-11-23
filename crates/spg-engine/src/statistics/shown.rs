//! What `pg_stats` and `pg_statistic` show of a column's statistics.

use super::ColumnStats;

/// `n_distinct`: how many values there are, or, past a tenth of the rows
/// the table was measured with, the share of them, negated.
#[allow(clippy::cast_precision_loss)]
pub(crate) fn shown_n_distinct(stats: &ColumnStats) -> f32 {
    let (rows, found) = (stats.rows as f32, stats.n_distinct as f32);
    if stats.rows > 0 && found > 0.1 * rows {
        -(found / rows)
    } else {
        found
    }
}

#[cfg(test)]
mod tests {
    use crate::statistics::{ColumnStats, Statistics};

    #[test]
    fn an_image_without_row_counts_reads() {
        let mut s = Statistics::new();
        let stats = ColumnStats {
            null_frac: 0.0,
            n_distinct: 5,
            histogram_bounds: alloc::vec!["a".into()],
            rows: 20,
        };
        assert!((super::shown_n_distinct(&stats) + 0.25).abs() < 1e-6);
        s.set("#1".into(), "a".into(), stats);
        let now = s.serialize();
        assert_eq!(Statistics::deserialize(&now).unwrap(), s);
        let before = Statistics::deserialize(&now[..now.len() - 8]).unwrap();
        let read = before.get("#1", "a").unwrap();
        assert_eq!((read.rows, read.n_distinct), (0, 5));
        assert!((super::shown_n_distinct(read) - 5.0).abs() < 1e-6);
        assert!(Statistics::deserialize(&now[..now.len() - 3]).is_err());
    }
}
