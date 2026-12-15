//! MySQL hands an AUTO_INCREMENT value to a row only when the row is
//! inserted. An `INSERT IGNORE` row that is skipped, or an `ON DUPLICATE
//! KEY UPDATE` row that updates instead, takes none, so the rows that are
//! inserted number on without a gap (MySQL 9.7: `(1),(2),(3)` with 1
//! already present gives 2, 3). A MySQL BEFORE INSERT trigger runs before
//! that: it reads 0 for the value still to come, and a row it gives a
//! value of its own takes none. The statement's reservation still covers
//! every row, which `reserve_mysql_auto` takes before the rows are read.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, FunctionDef, NumericKind, Value};

/// An auto column's next value, and the last its type holds: past that
/// one MySQL hands it out again.
struct Cursor {
    next: i64,
    last: i64,
}

/// The values a statement's rows generate, handed out as the rows are kept.
pub(crate) struct AutoRenumber {
    /// For each row, the auto columns whose value the statement generated.
    minted: Vec<Vec<usize>>,
    /// Every auto column and the value its next generated row takes.
    cursors: BTreeMap<usize, Cursor>,
    /// The first value a kept row generated: `LAST_INSERT_ID()`.
    first_auto: Option<i64>,
    /// The last auto value a kept or updated row was written with.
    last_written: Option<i64>,
    /// A MySQL trigger sees the rows first.
    triggered: bool,
    /// `NO_AUTO_VALUE_ON_ZERO`: a 0 a row is written with is its value.
    zero_is_written: bool,
}

impl AutoRenumber {
    /// Give row `r` the values it would take if it were inserted now.
    pub(super) fn assign(&self, r: usize, values: &mut [Value<'static>]) {
        for &c in &self.minted[r] {
            let cursor = &self.cursors[&c];
            values[c] = same_kind(&values[c], cursor.next.min(cursor.last));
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
            } else {
                self.last_written = Some(n);
            }
            cursor.next = cursor.next.max(n.saturating_add(1));
        }
    }

    /// Row `r` updates the row it conflicts with. A trigger's proposed id is
    /// not the id of that row.
    pub(super) fn updates(
        &mut self,
        r: usize,
        proposed: &[Value<'static>],
        old: &[Value<'static>],
    ) {
        let values = if self.triggered { old } else { proposed };
        for &c in self.cursors.keys().filter(|c| !self.minted[r].contains(c)) {
            self.last_written = int_of(&values[c]).or(self.last_written);
        }
    }

    /// The trigger supplied every id this INSERT wrote.
    pub(crate) fn wrote_no_generated_id(&self) -> bool {
        self.triggered && self.first_auto.is_none()
    }

    /// Row `r` as its triggers see it: 0 for each value still to come.
    /// Answers a 0 of each auto column's kind, for [`Self::fired`].
    pub(crate) fn hide(
        &self,
        r: usize,
        values: &mut [Value<'static>],
    ) -> Vec<(usize, Value<'static>)> {
        if !self.triggered {
            return Vec::new();
        }
        let zeros = self.cursors.keys().map(|&c| (c, same_kind(&values[c], 0)));
        let zeros: Vec<_> = zeros.collect();
        for (c, zero) in &zeros {
            if self.minted[r].contains(c) {
                values[*c] = zero.clone();
            }
        }
        zeros
    }

    /// Row `r`, through its triggers, is the `at`-th the statement goes on
    /// with. A value they left or made 0, or made NULL, is generated; with
    /// `now` the row is sure to be inserted and takes it at once.
    pub(crate) fn fired(
        &mut self,
        (r, at): (usize, usize),
        zeros: Vec<(usize, Value<'static>)>,
        values: &mut [Value<'static>],
        now: bool,
    ) {
        let mut minted = core::mem::take(&mut self.minted[r]);
        for (c, zero) in zeros {
            let omitted = minted.contains(&c);
            let generated = values[c].is_null()
                || (int_of(&values[c]) == Some(0) && (omitted || !self.zero_is_written));
            minted.retain(|m| *m != c);
            if generated {
                minted.push(c);
                values[c] = zero;
            }
        }
        self.minted[at] = minted;
        if now {
            self.assign(at, values);
            self.keep(at, values);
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
        Value::SmallInt(_) => Value::SmallInt(i16::try_from(n).expect("within the column's type")),
        Value::Int(_) => Value::Int(i32::try_from(n).expect("within the column's type")),
        Value::Numeric { scale, kind, .. } => Value::Numeric {
            scaled: i128::from(n),
            scale: *scale,
            kind: *kind,
        },
        _ => Value::BigInt(n),
    }
}

/// The next value of auto column `at`, the last its type holds over and
/// over: MySQL says then that the value is there already.
pub(super) fn mint(
    table: &spg_storage::Table,
    (i, col): (usize, &ColumnSchema),
    seq_floors: &BTreeMap<usize, crate::auto_counter::SeqCounter>,
    cursors: &mut BTreeMap<usize, i64>,
) -> Result<i64, crate::EngineError> {
    let next = match cursors.get(&i) {
        Some(n) => *n,
        None => crate::auto_counter::auto_cursor_seed(table, i, col, seq_floors)?,
    };
    cursors.insert(i, next.saturating_add(1));
    Ok(next.min(last_of(col)))
}

/// The last value `col` holds.
fn last_of(col: &ColumnSchema) -> i64 {
    let fit = crate::conversions::mysql_ignore_fit(Value::BigInt(i64::MAX), col);
    int_of(&fit).unwrap_or(i64::MAX)
}

/// What an INSERT's rows were read as: how many, the `(row, column)` of
/// each value generated, and whether a 0 is a value.
pub(super) struct Read<'a> {
    pub(super) rows: usize,
    pub(super) minted: &'a [(usize, usize)],
    pub(super) zero_is_written: bool,
}

impl crate::Engine {
    /// The renumbering a MySQL `INSERT IGNORE` or `ON DUPLICATE KEY UPDATE`
    /// statement needs when it generated any value, and any INSERT a MySQL
    /// trigger in `before` sees first.
    pub(super) fn mysql_auto_renumber(
        &self,
        on_conflict: Option<&spg_sql::ast::OnConflictClause>,
        before: &[(FunctionDef, String, String)],
        table: &spg_storage::Table,
        seq_floors: &BTreeMap<usize, crate::auto_counter::SeqCounter>,
        read: &Read<'_>,
    ) -> Result<Option<AutoRenumber>, crate::EngineError> {
        let lowered = on_conflict.is_some_and(|c| c.mysql_lowered);
        let triggered = (before.iter())
            .any(|(fd, ..)| fd.language == crate::mysql_triggers::LANGUAGE)
            && self.sess().speaks_mysql;
        if !triggered && (!lowered || read.minted.is_empty()) {
            return Ok(None);
        }
        let mut cursors = BTreeMap::new();
        let columns = table.schema().columns.iter().enumerate();
        for (i, col) in columns.filter(|(_, c)| c.auto_increment) {
            let next = crate::auto_counter::auto_cursor_seed(table, i, col, seq_floors)?;
            let last = last_of(col);
            cursors.insert(i, Cursor { next, last });
        }
        if cursors.is_empty() {
            return Ok(None);
        }
        let mut minted = alloc::vec![Vec::new(); read.rows];
        for &(r, c) in read.minted {
            minted[r].push(c);
        }
        Ok(Some(AutoRenumber {
            minted,
            cursors,
            first_auto: None,
            last_written: None,
            triggered,
            zero_is_written: read.zero_is_written,
        }))
    }

    /// The ids of a statement whose rows have all been given theirs: the OK
    /// packet's is the first generated, or with none the last written.
    pub(super) fn publish_renumbered(&self, r: &AutoRenumber) {
        self.publish_insert_ids(r.first_auto, r.first_auto.or(r.last_written));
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
