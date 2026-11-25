//! 9.2.0 — maintaining a table takes MAINTAIN on it, which its owner holds
//! and `pg_maintain` gives on every table, and CHECKPOINT takes
//! `pg_checkpoint`: VACUUM and ANALYZE skip, with a warning, a table the
//! role may not maintain; REINDEX, CLUSTER, REFRESH and LOCK TABLE refuse
//! it. Any role could do all of them. Expected values are PostgreSQL 18.6's.

use crate::e2e_collations_920::notices;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

fn refuses(s: &mut std::net::TcpStream, sql: &str, message: &str) {
    let (code, got, _) = refused(s, sql);
    assert_eq!((code.as_str(), got.as_str()), ("42501", message), "{sql}");
}

#[test]
fn maintenance_takes_maintain_and_checkpoint_takes_pg_checkpoint() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE m1",
        "CREATE ROLE m3",
        "GRANT pg_maintain, pg_checkpoint TO m3",
        "CREATE TABLE tm (a int)",
        "CREATE INDEX tmi ON tm (a)",
        "CREATE MATERIALIZED VIEW mv AS SELECT 1 AS x",
        "SET ROLE m1",
    ] {
        ok(&mut s, sql);
    }
    refuses(
        &mut s,
        "CHECKPOINT",
        "permission denied to execute CHECKPOINT command",
    );
    refuses(&mut s, "REINDEX TABLE tm", "permission denied for table tm");
    refuses(
        &mut s,
        "REINDEX INDEX tmi",
        "permission denied for index tmi",
    );
    refuses(
        &mut s,
        "CLUSTER tm USING tmi",
        "permission denied for table tm",
    );
    refuses(
        &mut s,
        "REFRESH MATERIALIZED VIEW mv",
        "permission denied for materialized view mv",
    );
    ok(&mut s, "BEGIN");
    refuses(
        &mut s,
        "LOCK TABLE tm IN ACCESS EXCLUSIVE MODE",
        "permission denied for table tm",
    );
    ok(&mut s, "ROLLBACK");
    let warned = |s: &mut std::net::TcpStream, sql: &str| -> Vec<String> {
        notices(s, sql).into_iter().map(|(m, _)| m).collect()
    };
    assert_eq!(
        warned(&mut s, "VACUUM tm"),
        ["permission denied to vacuum \"tm\", skipping it"]
    );
    // after each of the 68 system tables, as PostgreSQL 18.6 warns of them
    let all = warned(&mut s, "VACUUM ANALYZE");
    assert_eq!(all.len(), 70, "{all:?}");
    assert_eq!(
        all[68..],
        [
            "permission denied to vacuum \"tm\", skipping it",
            "permission denied to vacuum \"mv\", skipping it"
        ]
    );
    assert_eq!(
        warned(&mut s, "ANALYZE tm"),
        ["permission denied to analyze \"tm\", skipping it"]
    );
    for sql in ["RESET ROLE", "GRANT MAINTAIN ON tm TO m1", "SET ROLE m1"] {
        ok(&mut s, sql);
    }
    assert_eq!(warned(&mut s, "VACUUM tm"), Vec::<String>::new());
    for sql in [
        "REINDEX TABLE tm",
        "BEGIN",
        "LOCK TABLE tm IN ACCESS EXCLUSIVE MODE",
        "ROLLBACK",
        "RESET ROLE",
        "SET ROLE m3",
        "CHECKPOINT",
        "CLUSTER tm USING tmi",
        "REFRESH MATERIALIZED VIEW mv",
        "RESET ROLE",
    ] {
        ok(&mut s, sql);
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
