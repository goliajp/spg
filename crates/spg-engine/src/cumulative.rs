//! The cumulative statistics as a whole: kept over a clean shutdown,
//! reset by `pg_stat_reset()` and after a crash, as PostgreSQL's are.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;
use core::sync::atomic::{AtomicU64, Ordering};

use spg_storage::{OidClass, Table};

use crate::{Engine, MaintenanceStats};

/// The form the image is in.
const HEADER: &str = "spg statistics 1";

impl MaintenanceStats {
    fn values(&self) -> [i64; 13] {
        let n = |v: u64| i64::try_from(v).unwrap_or(i64::MAX);
        let t = |v: Option<i64>| v.unwrap_or(i64::MIN);
        [
            n(self.vacuum_count),
            n(self.autovacuum_count),
            n(self.analyze_count),
            n(self.autoanalyze_count),
            n(self.total_vacuum_us),
            n(self.total_autovacuum_us),
            n(self.total_analyze_us),
            n(self.total_autoanalyze_us),
            t(self.last_vacuum_us),
            t(self.last_autovacuum_us),
            t(self.last_analyze_us),
            n(self.mod_since_analyze),
            n(self.ins_since_vacuum),
        ]
    }

    fn of(v: &[i64]) -> Self {
        let n = |i: usize| v.get(i).map_or(0, |v| u64::try_from(*v).unwrap_or(0));
        let t = |i: usize| v.get(i).copied().filter(|t| *t != i64::MIN);
        Self {
            vacuum_count: n(0),
            autovacuum_count: n(1),
            analyze_count: n(2),
            autoanalyze_count: n(3),
            total_vacuum_us: n(4),
            total_autovacuum_us: n(5),
            total_analyze_us: n(6),
            total_autoanalyze_us: n(7),
            last_vacuum_us: t(8),
            last_autovacuum_us: t(9),
            last_analyze_us: t(10),
            mod_since_analyze: n(11),
            ins_since_vacuum: n(12),
        }
    }
}

fn line(out: &mut String, kind: char, oid: u32, values: &[i64]) {
    let _ = write!(out, "{kind} {oid}");
    for v in values {
        let _ = write!(out, " {v}");
    }
    out.push('\n');
}

impl Engine {
    fn database_counters(&self) -> [&AtomicU64; 5] {
        let s = &self.shared;
        [
            &s.xact_commit,
            &s.xact_rollback,
            &s.stat_tup_inserted,
            &s.stat_tup_updated,
            &s.stat_tup_deleted,
        ]
    }

    /// The statistics as the next start reads them
    /// ([`Self::load_cumulative_statistics`]).
    #[must_use]
    pub fn cumulative_statistics(&self) -> Vec<u8> {
        let mut out = String::from(HEADER);
        out.push('\n');
        let of = |v: u64| i64::try_from(v).unwrap_or(i64::MAX);
        let counts = self
            .database_counters()
            .map(|c| of(c.load(Ordering::Relaxed)));
        line(&mut out, 'd', 0, &counts);
        let reset = self.shared.stats_reset.load(Ordering::Relaxed);
        line(&mut out, 'r', 0, &[reset]);
        let cat = self.active_catalog();
        let writes = self.shared.table_write_stats.lock();
        let maintenance = self.shared.table_maintenance_stats.lock();
        for t in cat.iter_tables() {
            let key = &t.schema().name;
            let Some(oid) = cat.oid_of(OidClass::Table, key) else {
                continue;
            };
            line(&mut out, 's', oid, &t.scan_stats().values());
            if let Some((i, u, d)) = writes.get(key) {
                line(&mut out, 'w', oid, &[of(*i), of(*u), of(*d)]);
            }
            if let Some(m) = maintenance.get(key) {
                line(&mut out, 'm', oid, &m.values());
            }
            for (n, ix) in t.indices().iter().enumerate() {
                line(
                    &mut out,
                    'i',
                    oid,
                    &[n as i64]
                        .iter()
                        .copied()
                        .chain(ix.usage.values())
                        .collect::<Vec<_>>(),
                );
            }
        }
        out.into_bytes()
    }

    /// Read back what [`Self::cumulative_statistics`] wrote; whether it
    /// was in a form this reads.
    pub fn load_cumulative_statistics(&self, image: &[u8]) -> bool {
        let Ok(text) = core::str::from_utf8(image) else {
            return false;
        };
        let mut lines = text.lines();
        if lines.next() != Some(HEADER) {
            return false;
        }
        let cat = self.active_catalog();
        for l in lines {
            let mut words = l.split(' ');
            let (Some(kind), Some(oid)) = (words.next(), words.next()) else {
                continue;
            };
            let v: Vec<i64> = words.filter_map(|w| w.parse().ok()).collect();
            if kind == "d" {
                for (c, v) in self.database_counters().into_iter().zip(&v) {
                    c.store(u64::try_from(*v).unwrap_or(0), Ordering::Relaxed);
                }
                continue;
            }
            if let ("r", [at]) = (kind, v.as_slice()) {
                self.shared.stats_reset.store(*at, Ordering::Relaxed);
                continue;
            }
            let key = oid
                .parse()
                .ok()
                .and_then(|o| cat.object_for_oid(OidClass::Table, o));
            let Some(t) = key.and_then(|k| cat.get_by_key(k)) else {
                continue;
            };
            let name = t.schema().name.clone();
            match (kind, v.as_slice()) {
                ("s", v) => t.scan_stats().set(v),
                ("w", [i, u, d]) => {
                    let of = |v: &i64| u64::try_from(*v).unwrap_or(0);
                    let counts = (of(i), of(u), of(d));
                    self.shared.table_write_stats.lock().insert(name, counts);
                }
                ("m", v) => {
                    let m = MaintenanceStats::of(v);
                    self.shared.table_maintenance_stats.lock().insert(name, m);
                }
                ("i", [n, v @ ..]) => {
                    let n = usize::try_from(*n).unwrap_or(usize::MAX);
                    if let Some(ix) = t.indices().get(n) {
                        ix.usage.set(v);
                    }
                }
                _ => {}
            }
        }
        true
    }

    /// Rows a statement wrote to `table`, whether or not it returned them.
    pub(crate) fn count_writes(&mut self, table: &str, ins: usize, upd: usize, del: usize) {
        if ins + upd + del == 0 {
            return;
        }
        let (ins, upd, del) = (ins as u64, upd as u64, del as u64);
        self.note_table_write(table, ins, upd, del);
        let s = &self.shared;
        s.stat_tup_inserted.fetch_add(ins, Ordering::Relaxed);
        s.stat_tup_updated.fetch_add(upd, Ordering::Relaxed);
        s.stat_tup_deleted.fetch_add(del, Ordering::Relaxed);
    }

    fn reset_table(&self, t: &Table) {
        let key = &t.schema().name;
        self.shared.forget_table_stats(key);
        t.scan_stats().set(&[]);
        for ix in t.indices() {
            ix.usage.set(&[]);
        }
    }

    /// Start every count again, as after a crash.
    pub fn forget_cumulative_statistics(&self) {
        for c in self.database_counters() {
            c.store(0, Ordering::Relaxed);
        }
        for t in self.active_catalog().iter_tables() {
            self.reset_table(t);
        }
        self.shared.stats_reset.store(0, Ordering::Relaxed);
    }

    /// `pg_stat_reset()`.
    pub(crate) fn reset_cumulative_statistics(&self) {
        self.forget_cumulative_statistics();
        let now = self.clock.map_or(0, |f| f());
        self.shared.stats_reset.store(now, Ordering::Relaxed);
    }

    /// `pg_stat_reset_single_table_counters(oid)`, of a table or an index.
    pub(crate) fn reset_relation_statistics(&self, oid: i64) {
        let cat = self.active_catalog();
        for t in cat.iter_tables() {
            let key = &t.schema().name;
            if crate::system_catalog::relation_oid(cat, key) == Some(oid) {
                self.reset_table(t);
            }
            for ix in t.indices() {
                if crate::system_catalog::relation_oid(cat, &ix.name) == Some(oid) {
                    ix.usage.set(&[]);
                }
            }
        }
    }

    /// When the database's statistics were last reset, if they were.
    pub(crate) fn statistics_reset_at(&self) -> Option<i64> {
        let at = self.shared.stats_reset.load(Ordering::Relaxed);
        (at != 0).then_some(at)
    }
}
