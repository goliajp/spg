//! The counter behind a column that numbers its rows — `serial`, an
//! identity column, `DEFAULT nextval(…)` — during an INSERT.

use alloc::borrow::Cow;
use alloc::string::String;

use spg_storage::{ColumnSchema, StorageError};

use crate::EngineError;
use crate::sequence::names;

/// The sequence a numbered column of the table keyed `table` draws from:
/// the one its default names, the one an identity column was given, else
/// `<table>_<col>_seq`, a `serial`'s. A default naming a sequence that is
/// gone, which a release before 9.2 left behind, counts in the last too.
pub(crate) fn column_counter_sequence(
    cat: &spg_storage::Catalog,
    table: &str,
    col: &ColumnSchema,
) -> String {
    if let Some(text) = &col.default_text {
        if let Some((name, true)) = names::nextval_name(text) {
            return names::sequence_written_in(cat, &name);
        }
        if let Some(key) = names::default_sequence(cat, text, table) {
            return names::exact(cat, &key).into_owned();
        }
    }
    let key = match col.identity {
        Some(_) => crate::sequence::identity::identity_sequence_key(cat, table, col),
        None => alloc::format!("{table}_{}_seq", col.name),
    };
    match names::exact(cat, &key) {
        Cow::Owned(key) => key,
        Cow::Borrowed(_) => key,
    }
}

/// v7.39 (round 433) — the statement-local AUTO_INCREMENT cursor's starting
/// point for `col`: the table's next value, floored by any sequence restart.
/// Extracted so the generate path and the explicit-value bump path below can
/// never seed from different places.
/// RD-12 — the next value for a `serial` / `DEFAULT nextval(…)` column.
///
/// The table's maximum plus one, where PostgreSQL reads a counter that
/// knows nothing about the table. After a row supplies its own id, the
/// two part company: three inserts with `50` in the middle give
/// PostgreSQL `1, 2, 50` and give us `1, 50, 51`.
///
/// Neither is simply right. PostgreSQL's counter will eventually reach
/// 50 and collide; ours never hands out a value the table already
/// holds. The COST of ours is closed — v7.38.19 reads the column's
/// B-tree instead of walking every row, 3.666 ms to 1.106 on a
/// 200,000-row table against PostgreSQL's 1.075 — so what remains is
/// the decision. `docs/RECORDED_DELTAS.md` carries the measurements.
pub(crate) fn auto_cursor_seed(
    table: &spg_storage::Table,
    i: usize,
    col: &ColumnSchema,
    seq_floors: &alloc::collections::BTreeMap<usize, SeqCounter>,
) -> Result<i64, EngineError> {
    let base = table.next_auto_value(i).ok_or_else(|| {
        EngineError::Unsupported(alloc::format!(
            "AUTO_INCREMENT applies to integer columns only (column `{}`)",
            col.name
        ))
    })?;
    Ok(base.max(seq_floors.get(&i).map_or(i64::MIN, |c| c.floor)))
}

/// The sequence behind a PostgreSQL auto column, as it stood when the
/// statement began.
pub(crate) struct SeqCounter {
    /// Where MySQL's table-derived counter may not go below.
    pub(crate) floor: i64,
    pub(crate) def: spg_storage::SequenceDef,
    /// The key the statement holds the sequence under when another
    /// column's default draws from it too: both then take turns.
    pub(crate) shared: Option<String>,
}

impl SeqCounter {
    /// A counter no default of the statement shares.
    pub(crate) const fn own(floor: i64, def: spg_storage::SequenceDef) -> Self {
        Self {
            floor,
            def,
            shared: None,
        }
    }

    /// The value `nextval` hands out after `last`, or first when `None`.
    fn next(&self, last: Option<i64>) -> Result<i64, EngineError> {
        let mut d = self.def.clone();
        if let Some(v) = last {
            d.last_value = v;
            d.is_called = true;
        }
        let name = d.name.clone();
        d.advance(&name).map_err(EngineError::Storage)
    }
}

/// 9.0.0 — PostgreSQL's auto value: the column's sequence and nothing
/// else. The table's MAX is MySQL's rule (an explicit `50` moves
/// `AUTO_INCREMENT` to 51 there, measured), not PostgreSQL's, where
/// `nextval` never consults the table.
///
/// 9.2.0 — stepped as the sequence says. The statement's cursor used to
/// add one, so `INCREMENT 3`, an identity's `START WITH` and a
/// descending sequence were all ignored by `DEFAULT nextval(…)`.
/// `auto_cursors` holds the last value this statement handed out.
pub(crate) fn pg_next_auto(
    table: &spg_storage::Table,
    i: usize,
    col: &ColumnSchema,
    seq_floors: &alloc::collections::BTreeMap<usize, SeqCounter>,
    auto_cursors: &mut alloc::collections::BTreeMap<usize, i64>,
) -> Result<i64, EngineError> {
    if let Some(key) = seq_floors.get(&i).and_then(|c| c.shared.as_deref()) {
        let v = crate::stmt_sequences::draw(key).map_err(EngineError::Storage)?;
        auto_cursors.insert(i, v);
        return Ok(v);
    }
    let next = match (seq_floors.get(&i), auto_cursors.get(&i).copied()) {
        (Some(c), Some(prev)) => c.next(Some(prev))?,
        (Some(c), None) => {
            let first = c.next(None)?;
            // `ALTER … RESTART WITH n` records a floor on the column; it
            // is the counter's new position, so it wins over where the
            // sequence stood.
            match col.auto_restart {
                Some(floor) if c.def.increment > 0 => first.max(floor),
                _ => first,
            }
        }
        (None, Some(prev)) => prev + 1,
        (None, None) => {
            // `nextval('s'::text)`, looked up at each use
            if let Some((name, true)) = col.default_text.as_deref().and_then(names::nextval_name) {
                let name = name.into_owned();
                return Err(StorageError::TableNotFound { name }.into());
            }
            auto_cursor_seed(table, i, col, seq_floors)?
        }
    };
    auto_cursors.insert(i, next);
    Ok(next)
}

#[cfg(test)]
mod tests {
    use crate::{Engine, QueryResult};
    use spg_storage::Value;

    fn inserted(e: &mut Engine, table: &str) -> Value<'static> {
        let sql = alloc::format!("INSERT INTO {table} (v) VALUES (1) RETURNING id");
        match e.execute(&sql).unwrap() {
            QueryResult::Rows { rows, .. } => rows[0].values[0].clone().into_owned(),
            other => panic!("{other:?}"),
        }
    }

    /// A release before 9.2 stored the name as the statement wrote it.
    #[test]
    fn a_default_stored_without_a_schema_still_counts() {
        let mut e = Engine::new();
        for sql in [
            "CREATE SCHEMA app",
            "CREATE SEQUENCE s START 10",
            "CREATE SEQUENCE app.s START 20",
            "CREATE SEQUENCE app.own START 30",
            "CREATE SEQUENCE \"Mix\" START 40",
        ] {
            e.execute(sql).unwrap();
        }
        for (i, (table, written, want)) in [
            ("a", "s", [10, 11]),
            ("app.b", "s", [12, 13]),
            ("app.c", "own", [30, 31]),
            ("d", "Mix", [40, 41]),
            ("f", "gone", [1, 2]),
            ("app.g", "gone", [1, 2]),
        ]
        .into_iter()
        .enumerate()
        {
            e.execute(&alloc::format!(
                "CREATE TABLE {table} (id int DEFAULT nextval('s'), v int)"
            ))
            .unwrap();
            let key = e.active_catalog().stored_relation_key(table);
            let key = spg_sql::namespace::key_from_text(&key);
            let t = e.active_catalog_mut().get_by_key_mut(&key).unwrap();
            t.schema_mut().columns[0].default_text =
                Some(alloc::format!("nextval('{written}'::regclass)"));
            for id in want {
                assert_eq!(inserted(&mut e, table), Value::Int(id), "{i} {table}");
            }
        }
    }
}
