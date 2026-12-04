//! What a role sees of other roles' sessions and statements. As in
//! PostgreSQL 18.6, a role that may not read all statistics (not a
//! superuser, not a `pg_read_all_stats` or `pg_monitor` member) sees a
//! session or statement of a role whose privileges it does not hold with
//! the statement text replaced by `<insufficient privilege>`; of a session
//! it still sees the database, pid, user and application name, and
//! nothing else.

use alloc::collections::BTreeSet;
use alloc::string::String;

use spg_storage::{Row, Value};

use crate::Engine;

const HIDDEN: &str = "<insufficient privilege>";

/// `pg_stat_activity` columns hidden from such a role, by position; the
/// query (20) is replaced instead. Shown: datid, datname, pid, usesysid,
/// usename, application_name and backend_xmin.
const PG_ACTIVITY_NULLED: [usize; 14] = [3, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 19, 21];
const PG_ACTIVITY_USER: usize = 5;
const PG_ACTIVITY_QUERY: usize = 20;
/// `spg_stat_activity`: `user` and `current_sql`.
const SPG_ACTIVITY_USER: usize = 1;
const SPG_ACTIVITY_SQL: usize = 3;

fn text_of<'r>(row: &'r Row<'_>, at: usize) -> Option<&'r str> {
    match &row.values[at] {
        Value::Text(s) => Some(s),
        _ => None,
    }
}

fn hidden() -> Value<'static> {
    Value::text(String::from(HIDDEN))
}

impl Engine {
    /// Hide, in `pg_stat_activity` rows, the sessions the reader may not see.
    pub(super) fn mask_pg_stat_activity(&self, rows: &mut [Row<'static>]) {
        let may_see = self.stats_reader();
        for row in rows {
            if text_of(row, PG_ACTIVITY_USER).is_some_and(&may_see) {
                continue;
            }
            for at in PG_ACTIVITY_NULLED {
                row.values[at] = Value::Null;
            }
            row.values[PG_ACTIVITY_QUERY] = hidden();
        }
    }

    /// Hide, in `spg_stat_activity` rows, what the sessions the reader may
    /// not see are running.
    pub(super) fn mask_spg_stat_activity(&self, rows: &mut [Row<'static>]) {
        let may_see = self.stats_reader();
        for row in rows {
            if !text_of(row, SPG_ACTIVITY_USER).is_some_and(&may_see) {
                row.values[SPG_ACTIVITY_SQL] = hidden();
            }
        }
    }
}

/// Whether a reader may see a recorded statement's text: when it may see
/// any of the roles that ran it.
pub(super) fn statement_shown(may_see: &impl Fn(&str) -> bool, ran_by: &BTreeSet<String>) -> bool {
    ran_by.iter().any(|r| may_see(r))
}

/// A recorded statement's text, or the placeholder when it is not shown.
pub(super) fn statement_text(shown: bool, sql: String) -> String {
    if shown { sql } else { String::from(HIDDEN) }
}
