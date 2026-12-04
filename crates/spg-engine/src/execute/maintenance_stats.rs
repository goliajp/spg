//! The VACUUM and ANALYZE counters a table's statistics views read.

use crate::Engine;

impl Engine {
    /// 9.0.5 — a VACUUM over `table` finished, `auto` the daemon's, counted apart as on PG.
    pub(crate) fn note_vacuum(&mut self, table: &str, at_us: i64, took_us: u64, auto: bool) {
        let mut maintenance = self.shared.table_maintenance_stats.lock();
        let m = maintenance
            .entry(alloc::string::String::from(table))
            .or_default();
        m.ins_since_vacuum = 0;
        if auto {
            m.autovacuum_count = m.autovacuum_count.saturating_add(1);
            m.total_autovacuum_us = m.total_autovacuum_us.saturating_add(took_us);
            m.last_autovacuum_us = Some(at_us);
        } else {
            m.vacuum_count = m.vacuum_count.saturating_add(1);
            m.total_vacuum_us = m.total_vacuum_us.saturating_add(took_us);
            m.last_vacuum_us = Some(at_us);
        }
    }

    /// 9.0.5 — an ANALYZE over `table` finished, rolled back or not later.
    pub(crate) fn note_analyze(&mut self, table: &str, at_us: Option<i64>, whole: bool) {
        let mut maintenance = self.shared.table_maintenance_stats.lock();
        let m = maintenance
            .entry(alloc::string::String::from(table))
            .or_default();
        // a column list leaves the count for the next ANALYZE of the whole
        if whole {
            m.mod_since_analyze = 0;
        }
        m.analyze_count = m.analyze_count.saturating_add(1);
        m.last_analyze_us = at_us.or(m.last_analyze_us);
    }
}
