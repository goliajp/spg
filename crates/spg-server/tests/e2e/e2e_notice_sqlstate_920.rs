//! 9.2.0 — a NOTICE or a WARNING carries its condition's SQLSTATE, as
//! PostgreSQL's do: 00000 and 01000 by default, the code of its own where
//! the condition has one. Every one carried 00000. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

fn codes(s: &mut std::net::TcpStream, sql: &str) -> Vec<(String, String)> {
    query(s, sql)
        .iter()
        .filter(|m| m.ty == b'N')
        .map(|m| {
            let get = |c| field(&m.body, c).unwrap_or_default();
            (get(b'C'), get(b'M'))
        })
        .collect()
}

#[test]
fn a_notice_carries_its_conditions_code() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE nt (a int)",
        "CREATE SEQUENCE nt_s",
        "CREATE ROLE nr",
    ] {
        ok(&mut s, sql);
    }
    for (sql, code, msg) in [
        ("COMMIT", "25P01", "there is no transaction in progress"),
        (
            "SET LOCAL work_mem = '4MB'",
            "25P01",
            "SET LOCAL can only be used in transaction blocks",
        ),
        (
            "CREATE TABLE IF NOT EXISTS nt (a int)",
            "42P07",
            "relation \"nt\" already exists, skipping",
        ),
        (
            "CREATE SCHEMA IF NOT EXISTS public",
            "42P06",
            "schema \"public\" already exists, skipping",
        ),
        (
            "ALTER TABLE nt ADD COLUMN IF NOT EXISTS a int",
            "42701",
            "column \"a\" of relation \"nt\" already exists, skipping",
        ),
        (
            "CREATE EXTENSION IF NOT EXISTS plpgsql",
            "42710",
            "extension \"plpgsql\" already exists, skipping",
        ),
        (
            "DROP TABLE IF EXISTS nosuch",
            "00000",
            "table \"nosuch\" does not exist, skipping",
        ),
        (
            "SELECT pg_advisory_unlock(42)",
            "01000",
            "you don't own a lock of type ExclusiveLock",
        ),
        (
            "GRANT INSERT ON nt_s TO nr",
            "0LP01",
            "sequence \"nt_s\" only supports USAGE, SELECT, and UPDATE privileges",
        ),
        (
            "CREATE AGGREGATE na(int) (sfunc = int4pl, stype = int, foo = 1)",
            "42601",
            "aggregate attribute \"foo\" not recognized",
        ),
    ] {
        assert_eq!(codes(&mut s, sql), [(code.into(), msg.into())], "{sql}");
    }
    ok(&mut s, "BEGIN");
    assert_eq!(
        codes(&mut s, "BEGIN"),
        [(
            "25001".into(),
            "there is already a transaction in progress".into()
        )]
    );
    ok(&mut s, "COMMIT");
    // a grantor without the grant option is told what it could not do
    for sql in [
        "CREATE ROLE nwa",
        "CREATE ROLE nwb",
        "GRANT SELECT ON nt TO nwa",
        "SET ROLE nwa",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        codes(&mut s, "GRANT SELECT ON nt TO nwb"),
        [(
            "01007".into(),
            "no privileges were granted for \"nt\"".into()
        )]
    );
    assert_eq!(
        codes(&mut s, "REVOKE SELECT ON nt FROM nwb").first(),
        Some(&(
            "01006".into(),
            "no privileges could be revoked for \"nt\"".into()
        ))
    );
    let _ = child.kill();
}
