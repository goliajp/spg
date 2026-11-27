//! A session's activity in its current transaction, which
//! `pg_stat_xact_user_tables` and the `pg_stat_get_xact_*` functions report
//! as PostgreSQL's backend-local counters: the scans its statements ran and
//! the rows they wrote, by table, and the scans of each index. A statement
//! counts its scans on its own thread; they join the session's count when
//! it ends. PostgreSQL hands these to its cumulative statistics when a
//! transaction ends at least a second after it last did, and keeps them
//! until then; so does this, and with no clock at every transaction's end.

use alloc::collections::BTreeMap;
use alloc::string::String;

use spg_storage::{ScanTally, Value};

use crate::Engine;
use crate::eval::functions::ids;

/// One session's counts: its scans, and its rows written by table key.
#[derive(Debug, Default)]
pub(crate) struct XactStats {
    scans: ScanTally,
    writes: BTreeMap<String, (u64, u64, u64)>,
    /// When the session's counts began, in microseconds.
    since: i64,
    /// Whether its transaction block was open when its last statement on
    /// the transaction path ended: a read-only statement opens or ends none.
    in_tx: bool,
}

/// How long counts wait to be handed on, as PostgreSQL's
/// `PGSTAT_MIN_INTERVAL`.
const HAND_ON_US: i64 = 1_000_000;

impl Engine {
    /// v7.39 (round 192) — bump the engine-side per-table DML
    /// counters (pg_stat_user_tables n_tup_*). Non-transactional by
    /// design, like PG's stats collector.
    pub(crate) fn note_table_write(&mut self, table: &str, ins: u64, upd: u64, del: u64) {
        // counted under the table's catalog key, which names its schema and database
        let cat = self.active_catalog();
        let key = cat.get(table).map_or_else(
            || alloc::string::String::from(table),
            |t| t.schema().name.clone(),
        );
        let mut writes = self.shared.table_write_stats.lock();
        let e = writes.entry(key.clone()).or_insert((0, 0, 0));
        e.0 = e.0.saturating_add(ins);
        e.1 = e.1.saturating_add(upd);
        e.2 = e.2.saturating_add(del);
        self.xact_note_write(&key, ins, upd, del);
        // the two "since" counters autovacuum and autoanalyze are judged on
        let mut maintenance = self.shared.table_maintenance_stats.lock();
        let m = maintenance.entry(key).or_default();
        m.mod_since_analyze = m
            .mod_since_analyze
            .saturating_add(ins)
            .saturating_add(upd)
            .saturating_add(del);
        m.ins_since_vacuum = m.ins_since_vacuum.saturating_add(ins);
    }

    /// Rows written to the table `key` by this session's transaction.
    pub(crate) fn xact_note_write(&self, key: &str, ins: u64, upd: u64, del: u64) {
        let mut all = self.observed_shared().xact_stats.lock();
        let mine = all
            .entry(self.observed_session())
            .or_insert_with(|| self.fresh_counts());
        let e = mine.writes.entry(String::from(key)).or_default();
        *e = (
            e.0.saturating_add(ins),
            e.1.saturating_add(upd),
            e.2.saturating_add(del),
        );
    }

    /// A statement ended: its scans join its session's, which are handed
    /// on when no transaction block is open. The transaction path knows
    /// whether one is; a read-only statement leaves that as it was.
    pub(crate) fn xact_statement_ended(&self) {
        let tally = spg_storage::take_scan_tally();
        let in_tx = self.current_tx.map(|t| self.is_tx_open(t));
        let mut all = self.observed_shared().xact_stats.lock();
        let session = self.observed_session();
        let mine = all.entry(session).or_insert_with(|| self.fresh_counts());
        spg_storage::merge_scan_tally(&mut mine.scans, tally);
        if let Some(open) = in_tx {
            mine.in_tx = open;
        }
        if self.hand_on_due(mine) {
            all.remove(&session);
        }
    }

    fn fresh_counts(&self) -> XactStats {
        // the statement's own reading: a host clock may count its calls
        let since = crate::clock::stmt_start_micros().unwrap_or(0);
        XactStats {
            since,
            ..XactStats::default()
        }
    }

    /// A statement begins: a session idle outside a transaction block hands
    /// its counts on, as PostgreSQL does while it waits.
    pub(crate) fn xact_idle(&self) {
        let mut all = self.observed_shared().xact_stats.lock();
        let session = self.observed_session();
        if all.get(&session).is_some_and(|m| self.hand_on_due(m)) {
            all.remove(&session);
        }
    }

    /// Outside a transaction block, a second after the counts began.
    fn hand_on_due(&self, m: &XactStats) -> bool {
        let now = crate::clock::stmt_start_micros();
        !m.in_tx
            && (self.clock.is_none()
                || now.is_some_and(|t| t >= m.since.saturating_add(HAND_ON_US)))
    }
    /// `pg_stat_get_xact_*`(`oid`): this session's count for the table or
    /// index `oid` names in its transaction so far, the running statement's
    /// own scans included; 0 for an oid of neither, NULL for none.
    pub(crate) fn xact_stat(&self, id: u16, oid: Option<i64>) -> Option<Value<'static>> {
        let pick = |scans: (u64, u64), writes: (u64, u64, u64)| match id {
            ids::pg_stat_get_xact_numscans => Some(scans.0),
            ids::pg_stat_get_xact_tuples_returned | ids::pg_stat_get_xact_tuples_fetched => {
                Some(scans.1)
            }
            ids::pg_stat_get_xact_tuples_inserted => Some(writes.0),
            ids::pg_stat_get_xact_tuples_updated => Some(writes.1),
            ids::pg_stat_get_xact_tuples_deleted => Some(writes.2),
            ids::pg_stat_get_xact_tuples_hot_updated
            | ids::pg_stat_get_xact_tuples_newpage_updated => Some(0),
            _ => None,
        };
        pick((0, 0), (0, 0, 0))?;
        let Some(oid) = oid else {
            return Some(Value::Null);
        };
        let cat = self.active_catalog();
        let mut scans = ScanTally::default();
        let writes = {
            let all = self.observed_shared().xact_stats.lock();
            let mine = all.get(&self.observed_session());
            if let Some(m) = mine {
                scans = m.scans.clone();
            }
            mine.map(|m| m.writes.clone()).unwrap_or_default()
        };
        spg_storage::merge_scan_tally(&mut scans, spg_storage::peek_scan_tally());
        // an index answers for its own scans; a table for its sequential ones
        // (a table's own fetches are its bitmap heap scans', which SPG has none of)
        let index = crate::system_catalog::catalog_indexes(cat)
            .into_iter()
            .find(|ci| ci.oid == oid);
        let n = match index {
            Some(ci) => {
                let s = scans.indexes.get(&ci.key_name).copied().unwrap_or_default();
                pick(s, (0, 0, 0))
            }
            None => {
                let key = (cat.visible_relation_keys().into_iter())
                    .find(|k| crate::system_catalog::table_oid(cat, k) == oid);
                let s = key
                    .as_ref()
                    .and_then(|k| scans.tables.get(k))
                    .copied()
                    .unwrap_or_default();
                let s = if id == ids::pg_stat_get_xact_tuples_fetched {
                    (0, 0)
                } else {
                    s
                };
                let w = key
                    .as_ref()
                    .and_then(|k| writes.get(k))
                    .copied()
                    .unwrap_or_default();
                pick(s, w)
            }
        };
        n.map(|n| Value::BigInt(i64::try_from(n).unwrap_or(i64::MAX)))
    }
}
