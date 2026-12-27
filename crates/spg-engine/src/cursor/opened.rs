//! The table a cursor was opened on. A name is looked up once, as the
//! cursor opens: the search path, the role and what the name reaches may
//! all have changed by the next FETCH, which reads the same table or none.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, OidClass, Row, Table};

use super::current_of::{Source, oid_of};
use crate::{Engine, EngineError, TxId};

#[derive(Debug, Clone)]
pub(crate) struct Opened {
    /// its catalog key
    pub(super) key: String,
    /// its number at the opening
    pub(super) oid: Option<u32>,
}

impl Opened {
    pub(super) fn of(cat: &Catalog, table: &Table) -> Self {
        let key = table.schema().name.clone();
        let oid = cat.oid_of(OidClass::Table, &key);
        Self { key, oid }
    }

    /// Whether the key still holds the table.
    pub(super) fn stands(&self, cat: &Catalog, numbers: &Numbers) -> bool {
        let now = self.oid.and_then(|oid| numbers.now(oid));
        now.is_some() && cat.oid_of(OidClass::Table, &self.key) == now
    }

    /// The table, or that it is not there any more under its name.
    pub(super) fn read<'c>(
        &self,
        cat: &'c Catalog,
        numbers: &Numbers,
    ) -> Result<&'c Table, EngineError> {
        let table = cat.get_by_key(&self.key);
        table.filter(|_| self.stands(cat, numbers)).ok_or_else(|| {
            let name = spg_sql::namespace::relname(&self.key);
            EngineError::Unsupported(format!("relation \"{name}\" does not exist"))
        })
    }
}

/// The number now of each table a cursor holds by its number at the
/// opening, its rows' tables included. `None` once a rollback took the
/// table back: the next one made may be given the same number.
#[derive(Debug, Clone, Default)]
pub(crate) struct Numbers(BTreeMap<u32, Option<u32>>);

impl Numbers {
    pub(super) fn of(oids: impl IntoIterator<Item = u32>) -> Self {
        Self(oids.into_iter().map(|oid| (oid, Some(oid))).collect())
    }

    /// Those of `sources`, and of `rows` after their `shown` columns.
    pub(super) fn held(sources: &[Source], rows: &[Row<'_>], shown: usize) -> Self {
        let mut all = Self::of(sources.iter().filter_map(|s| s.table.oid));
        if sources.is_empty() {
            return all;
        }
        for row in rows {
            for oid in row.values[shown..].iter().step_by(2).filter_map(oid_of) {
                all.0.entry(oid).or_insert(Some(oid));
            }
        }
        all
    }

    pub(super) fn now(&self, oid: u32) -> Option<u32> {
        *self.0.get(&oid)?
    }

    fn renumber(&mut self, now: &impl Fn(u32) -> Option<u32>) {
        for oid in self.0.values_mut() {
            *oid = oid.and_then(now);
        }
    }
}

/// How many cursors a session has opened, and how many it named itself.
#[derive(Debug, Default)]
pub(crate) struct Portals {
    pub opened: u64,
    pub unnamed: u64,
}

/// The numbers each open cursor holds, by which of the session's it is.
pub(crate) type CursorNumbers = Vec<(u64, Numbers)>;

impl Engine {
    pub(crate) fn cursor_numbers(&self) -> CursorNumbers {
        let open = self.sess().cursors.values();
        open.map(|c| (c.nth, c.numbers.clone())).collect()
    }

    /// The catalog of `tx` took in what others committed, and the tables it
    /// made, numbered in `left`, were numbered again.
    pub(crate) fn renumber_cursor_tables(&mut self, tx: TxId, left: &Catalog) {
        let Some(st) = self.tx_catalogs.get(&tx) else {
            return;
        };
        // only numbers given on both sides since the copy was taken move
        if st.copy.aligned.next_oid() == self.world.catalog.next_oid() {
            return;
        }
        let (now, aligned) = (st.copy.catalog.clone(), st.copy.aligned.clone());
        for c in self.sess_mut().cursors.values_mut() {
            c.numbers.renumber(&|oid| {
                if aligned.object_for_oid(OidClass::Table, oid).is_some() {
                    return Some(oid);
                }
                now.oid_of(OidClass::Table, left.object_for_oid(OidClass::Table, oid)?)
            });
        }
    }

    /// After a rollback: a cursor on a table that went with it must not
    /// read the next one to take its number. `settled` holds the tables
    /// whose numbers are as they were, when others' may not be.
    pub(crate) fn forget_vanished_cursor_tables(&mut self, settled: Option<&Catalog>) {
        self.put_cursor_numbers_back(&Vec::new(), settled);
    }

    /// After a rollback to where `kept` was taken: the cursors open then
    /// hold what they held, and those opened since the tables still there.
    pub(crate) fn put_cursor_numbers_back(
        &mut self,
        kept: &CursorNumbers,
        settled: Option<&Catalog>,
    ) {
        let mut cursors = core::mem::take(&mut self.sess_mut().cursors);
        let now = self.active_catalog();
        let there = |cat: &Catalog, oid| cat.object_for_oid(OidClass::Table, oid).is_some();
        for c in cursors.values_mut() {
            if let Some((_, numbers)) = kept.iter().find(|(nth, _)| *nth == c.nth) {
                c.numbers = numbers.clone();
                continue;
            }
            c.numbers.renumber(&|oid| {
                // a temporary table's number is given once in the process
                let temporary = now.made_order(oid).0 != oid;
                let same = settled.is_none_or(|s| temporary || there(s, oid));
                (same && there(now, oid)).then_some(oid)
            });
        }
        self.sess_mut().cursors = cursors;
    }
}
