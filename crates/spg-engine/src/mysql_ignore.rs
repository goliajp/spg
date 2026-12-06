//! MySQL's `UPDATE IGNORE` and `DELETE IGNORE`, as MySQL 9.7 answers
//! them: what strict mode makes an error is a warning, and a row that
//! would break a unique key or a foreign key is left as it was, with the
//! error it would have raised as a warning (1062, 1451, 1452).

#[cfg(feature = "std")]
extern crate std;

use alloc::vec::Vec;

use spg_sql::ast::Statement;
use spg_storage::Value;

use crate::{Engine, EngineError};

#[cfg(feature = "std")]
std::thread_local! {
    static IGNORING: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
}

/// Whether the running statement was written with IGNORE.
pub(crate) fn ignoring() -> bool {
    #[cfg(feature = "std")]
    return IGNORING.with(core::cell::Cell::get);
    #[cfg(not(feature = "std"))]
    false
}

fn set_ignoring(on: bool) {
    #[cfg(feature = "std")]
    IGNORING.with(|i| i.set(on));
    #[cfg(not(feature = "std"))]
    let _ = on;
}

/// `planned` in the order the statement writes its rows: `order`'s
/// positions when it has one.
pub(crate) fn in_order<'p>(
    planned: &'p [(usize, Vec<Value<'static>>)],
    order: Option<&[usize]>,
) -> alloc::borrow::Cow<'p, [(usize, Vec<Value<'static>>)]> {
    let Some(order) = order else {
        return alloc::borrow::Cow::Borrowed(planned);
    };
    let at: hashbrown::HashMap<usize, usize> = planned
        .iter()
        .enumerate()
        .map(|(i, (p, _))| (*p, i))
        .collect();
    alloc::borrow::Cow::Owned(
        order
            .iter()
            .filter_map(|p| at.get(p).map(|&i| planned[i].clone()))
            .collect(),
    )
}

/// Whether `stmt` is an UPDATE or DELETE written with IGNORE.
fn ignores(stmt: &Statement) -> bool {
    match stmt {
        Statement::Update(u) => u.mysql_ignore,
        Statement::Delete(d) => d.mysql_ignore,
        _ => false,
    }
}

impl Engine {
    /// Runs an IGNORE statement as a non-strict one; the strictness to
    /// restore after it.
    pub(crate) fn relax_for_ignore(&mut self, stmt: &Statement) -> Option<bool> {
        if !ignores(stmt) {
            return None;
        }
        let strict = self.sess().mysql_strict;
        self.sess_settings_mut().mysql_strict = false;
        set_ignoring(true);
        Some(strict)
    }

    pub(crate) fn restore_after_ignore(&mut self, strict: Option<bool>) {
        if let Some(s) = strict {
            self.sess_settings_mut().mysql_strict = s;
            set_ignoring(false);
        }
    }

    fn warn_ignored(&mut self, code: u16, e: &EngineError) {
        let message = match self.mysql_fk_error(e.clone()) {
            EngineError::Unsupported(m) => m,
            other => alloc::string::ToString::to_string(&other),
        };
        self.sess_mut()
            .mysql_stmt_warnings
            .push(crate::MysqlWarning {
                level: "Warning",
                code,
                message,
            });
    }

    /// The rows of an UPDATE IGNORE that would duplicate a unique key, or
    /// set a foreign key to a value its parent lacks, taken out of
    /// `planned` in row order with a warning each. A row skipped for one
    /// key keeps its old values under every key, so the others are asked
    /// again until no row breaks any.
    pub(crate) fn skip_rows_that_break_keys(
        &mut self,
        (table, qualified): (&str, bool),
        planned: &mut Vec<(usize, Vec<Value<'static>>)>,
        order: Option<&[usize]>,
    ) -> Result<(), EngineError> {
        let key = self.target_key(table, qualified);
        let Some(t) = self.active_catalog().get_by_key(&key) else {
            return Ok(());
        };
        let old: Vec<Vec<Value<'static>>> = planned
            .iter()
            .map(|(p, _)| t.rows()[*p].values.clone())
            .collect();
        let fks = t.schema().foreign_keys.clone();
        let mut changed = hashbrown::HashSet::new();
        for ((_, new), old) in planned.iter().zip(&old) {
            changed.extend((0..new.len()).filter(|&i| old.get(i) != new.get(i)));
        }
        let deferred = self.uniques_deferred_now(table);
        loop {
            let at = core::cell::Cell::new(None);
            let checked = crate::constraints::enforce_unique_updates(
                self.active_catalog(),
                &key,
                &in_order(planned, order),
                &changed,
                &deferred,
                true,
                &self.check_snapshot(),
                Some(&at),
            );
            match (checked, at.get()) {
                (Ok(()), _) => break,
                (Err(e), Some(pos)) => {
                    self.warn_ignored(1062, &e);
                    planned.retain(|(p, _)| *p != pos);
                }
                (Err(e), None) => return Err(e),
            }
        }
        let fks = self.firing_checks(table, fks, 1);
        let fks = self.immediate_fks(&fks);
        let rows = core::mem::take(planned);
        for (pos, new) in rows {
            let row = &self
                .active_catalog()
                .get_by_key(&key)
                .map(|t| t.rows()[pos].values.clone());
            let broken = fks.iter().find_map(|fk| {
                let moved = fk
                    .local_columns
                    .iter()
                    .any(|&c| row.as_ref().and_then(|r| r.get(c)) != new.get(c));
                let found = moved.then(|| {
                    crate::constraints::enforce_fk_inserts(
                        self.active_catalog(),
                        table,
                        core::slice::from_ref(fk),
                        core::slice::from_ref(&new),
                        true,
                        &self.check_snapshot(),
                    )
                });
                found.and_then(Result::err)
            });
            match broken {
                Some(e) => self.warn_ignored(1452, &e),
                None => planned.push((pos, new)),
            }
        }
        Ok(())
    }

    /// The rows of a DELETE IGNORE a foreign key refuses to lose kept, in
    /// row order with a warning each.
    pub(crate) fn keep_referenced_rows(
        &mut self,
        table: &str,
        positions: &mut Vec<usize>,
        rows: &mut Vec<Vec<Value<'static>>>,
    ) -> Result<(), EngineError> {
        let candidates = core::mem::take(positions)
            .into_iter()
            .zip(core::mem::take(rows));
        for (pos, row) in candidates {
            let planned = crate::constraints::plan_fk_parent_deletions(
                self.active_catalog(),
                table,
                &[],
                core::slice::from_ref(&row),
                (
                    &self.check_snapshot(),
                    crate::constraints::ParentKeyView::Planned,
                ),
                &|state| self.fires_now(state),
            );
            match planned {
                Err(e) => self.warn_ignored(1451, &e),
                Ok(_) => {
                    positions.push(pos);
                    rows.push(row);
                }
            }
        }
        Ok(())
    }
}
