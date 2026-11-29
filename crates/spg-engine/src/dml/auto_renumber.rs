//! MySQL hands an AUTO_INCREMENT value to a row only when the row is
//! inserted. An `INSERT IGNORE` row that is skipped, or an `ON DUPLICATE
//! KEY UPDATE` row that updates instead, takes none, so the rows that are
//! inserted number on without a gap (MySQL 9.7: `(1),(2),(3)` with 1
//! already present gives 2, 3). The statement's reservation still covers
//! every row, which `reserve_mysql_auto` takes before the rows are read.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use spg_storage::{NumericKind, Value};

/// The values a statement's rows generate, handed out as the rows are kept.
pub(super) struct AutoRenumber {
    /// For each row, the auto columns whose value the statement generated.
    minted: Vec<Vec<usize>>,
    /// Every auto column and the value its next generated row takes.
    cursors: BTreeMap<usize, i64>,
    /// The first value a kept row generated: `LAST_INSERT_ID()`.
    pub(super) first_auto: Option<i64>,
    /// The first auto value a kept row holds, written or generated.
    pub(super) first_key: Option<i64>,
}

impl AutoRenumber {
    /// `minted` lists `(row, column)` for each generated value; `seeds` is
    /// where each auto column's counter stood when the statement began.
    pub(super) fn new(rows: usize, minted: &[(usize, usize)], seeds: BTreeMap<usize, i64>) -> Self {
        let mut per_row = alloc::vec![Vec::new(); rows];
        for &(r, c) in minted {
            per_row[r].push(c);
        }
        Self {
            minted: per_row,
            cursors: seeds,
            first_auto: None,
            first_key: None,
        }
    }

    /// Give row `r` the values it would take if it were inserted now.
    pub(super) fn assign(&self, r: usize, values: &mut [Value<'static>]) {
        for &c in &self.minted[r] {
            values[c] = same_kind(&values[c], self.cursors[&c]);
        }
    }

    /// Row `r` was inserted with `values`: the counters move past it.
    pub(super) fn keep(&mut self, r: usize, values: &[Value<'static>]) {
        for (&c, cursor) in &mut self.cursors {
            let Some(n) = int_of(&values[c]) else {
                continue;
            };
            if self.minted[r].contains(&c) {
                self.first_auto.get_or_insert(n);
            }
            self.first_key.get_or_insert(n);
            *cursor = (*cursor).max(n.saturating_add(1));
        }
    }
}

fn int_of(v: &Value<'_>) -> Option<i64> {
    match v {
        Value::SmallInt(n) => Some(i64::from(*n)),
        Value::Int(n) => Some(i64::from(*n)),
        Value::BigInt(n) => Some(*n),
        Value::Numeric {
            scaled,
            scale: 0,
            kind: NumericKind::Finite,
        } => i64::try_from(*scaled).ok(),
        _ => None,
    }
}

/// `n` in the representation `like` has: the column's coerced type.
fn same_kind(like: &Value<'static>, n: i64) -> Value<'static> {
    match like {
        Value::SmallInt(_) => Value::SmallInt(i16::try_from(n).expect("within the reservation")),
        Value::Int(_) => Value::Int(i32::try_from(n).expect("within the reservation")),
        Value::Numeric { scale, kind, .. } => Value::Numeric {
            scaled: i128::from(n),
            scale: *scale,
            kind: *kind,
        },
        _ => Value::BigInt(n),
    }
}

impl crate::Engine {
    /// The renumbering a MySQL `INSERT IGNORE` or `ON DUPLICATE KEY UPDATE`
    /// statement needs, when it generated any value.
    pub(super) fn mysql_auto_renumber(
        &self,
        on_conflict: Option<&spg_sql::ast::OnConflictClause>,
        table: &spg_storage::Table,
        column_meta: &[spg_storage::ColumnSchema],
        seq_floors: &BTreeMap<usize, crate::auto_counter::SeqCounter>,
        minted: &[(usize, usize)],
        rows: usize,
    ) -> Result<Option<AutoRenumber>, crate::EngineError> {
        let lowered = on_conflict.is_some_and(|c| c.mysql_lowered);
        if !lowered || minted.is_empty() {
            return Ok(None);
        }
        let mut seeds = BTreeMap::new();
        for (i, col) in column_meta
            .iter()
            .enumerate()
            .filter(|(_, c)| c.auto_increment)
        {
            seeds.insert(
                i,
                crate::auto_counter::auto_cursor_seed(table, i, col, seq_floors)?,
            );
        }
        Ok(Some(AutoRenumber::new(rows, minted, seeds)))
    }

    /// `LAST_INSERT_ID()` moves only when a value was generated; the OK
    /// packet's id also counts a written one.
    pub(super) fn publish_insert_ids(&self, first_auto: Option<i64>, first_key: Option<i64>) {
        use core::sync::atomic::Ordering::Relaxed;
        if let Some(v) = first_auto {
            self.sess().last_insert_id.store(v, Relaxed);
        }
        if let Some(v) = first_key {
            self.statement_insert_id.store(v, Relaxed);
        }
    }
}
