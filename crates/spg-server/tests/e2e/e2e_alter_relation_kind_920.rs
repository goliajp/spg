//! 9.2.0 — what a client sees of `ALTER … SET SCHEMA` refused for want of
//! CREATE on the target schema (no position, as on PostgreSQL 18.6, where
//! SPG pointed at the schema's name), and of an `IF EXISTS` that skips a
//! missing relation (a NOTICE, where SPG raised an error or said nothing).

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{PgMessage, field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

fn of_type(msgs: &[PgMessage], ty: u8, sql: &str) -> (Option<String>, Option<String>) {
    let m = msgs.iter().find(|m| m.ty == ty).expect(sql);
    (field(&m.body, b'M'), field(&m.body, b'P'))
}

#[test]
fn a_refused_move_has_no_position() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE r14",
        "CREATE SCHEMA sy",
        "GRANT CREATE ON SCHEMA public TO r14",
        "SET ROLE r14",
        "CREATE TABLE t14 (a int)",
        "CREATE VIEW v14 AS SELECT 1 AS a",
        "CREATE SEQUENCE s14",
        "CREATE TYPE ty14 AS (a int)",
    ] {
        ok(&mut s, sql);
    }
    for sql in [
        "ALTER TABLE t14 SET SCHEMA sy",
        "ALTER TABLE v14 SET SCHEMA sy",
        "ALTER VIEW v14 SET SCHEMA sy",
        "ALTER SEQUENCE s14 SET SCHEMA sy",
        "ALTER TYPE ty14 SET SCHEMA sy",
    ] {
        let want = Some(String::from("permission denied for schema sy"));
        assert_eq!(
            of_type(&query(&mut s, sql), b'E', sql),
            (want, None),
            "{sql}"
        );
    }
    let _ = child.kill();
}

#[test]
fn if_exists_skips_a_missing_relation_with_a_notice() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE SCHEMA sx");
    for sql in [
        "ALTER VIEW IF EXISTS nosuch RENAME TO z",
        "ALTER VIEW IF EXISTS nosuch OWNER TO postgres",
        "ALTER VIEW IF EXISTS nosuch SET SCHEMA sx",
        "ALTER MATERIALIZED VIEW IF EXISTS nosuch RENAME TO z",
        "ALTER MATERIALIZED VIEW IF EXISTS nosuch SET SCHEMA sx",
        "ALTER SEQUENCE IF EXISTS nosuch RENAME TO z",
        "ALTER SEQUENCE IF EXISTS nosuch OWNER TO postgres",
        "ALTER SEQUENCE IF EXISTS nosuch SET SCHEMA sx",
    ] {
        let msgs = query(&mut s, sql);
        assert!(msgs.iter().all(|m| m.ty != b'E'), "{sql}");
        let want = Some(String::from("relation \"nosuch\" does not exist, skipping"));
        assert_eq!(of_type(&msgs, b'N', sql).0, want, "{sql}");
    }
    let _ = child.kill();
}
