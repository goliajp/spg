//! 9.2.0 — the SQL value functions (`CURRENT_DATE`, `CURRENT_TIME(2)`,
//! `USER`, …) read back as the keywords PostgreSQL 18.6 shows. SPG showed
//! them as calls, `current_date()`, which PostgreSQL refuses as a syntax
//! error, so a `pg_dump` of any view using one failed to restore; and it
//! did not know `USER` at all. Expected texts are PostgreSQL 18.6's.

use std::net::TcpStream;

use crate::common;
use crate::e2e_error_position_900::{open, query, run};

/// Each `DataRow`'s columns joined with `|`.
fn rows(s: &mut TcpStream, sql: &str) -> Vec<String> {
    let msgs = query(s, sql);
    assert!(!msgs.iter().any(|m| m.ty == b'E'), "{sql}: refused");
    msgs.iter()
        .filter(|m| m.ty == b'D')
        .map(|d| {
            let n = u16::from_be_bytes([d.body[0], d.body[1]]) as usize;
            let (mut at, mut cols) = (2, Vec::new());
            for _ in 0..n {
                let len = i32::from_be_bytes(d.body[at..at + 4].try_into().unwrap()) as usize;
                cols.push(String::from_utf8_lossy(&d.body[at + 4..at + 4 + len]).into_owned());
                at += 4 + len;
            }
            cols.join("|")
        })
        .collect()
}

const B1: &str = " SELECT CURRENT_DATE AS d,\n    CURRENT_TIME AS t1,\n    \
    CURRENT_TIMESTAMP AS ts,\n    LOCALTIME AS lt,\n    LOCALTIMESTAMP AS lts,\n    \
    CURRENT_TIME(2) AS t2,\n    CURRENT_TIMESTAMP(3) AS ts3,\n    LOCALTIME(1) AS lt1,\n    \
    LOCALTIMESTAMP(0) AS lts0\n   FROM t;";

const B2: &str = " SELECT CURRENT_USER AS cu,\n    SESSION_USER AS su,\n    USER AS u,\n    \
    CURRENT_ROLE AS cr,\n    CURRENT_CATALOG AS cc,\n    CURRENT_SCHEMA AS cs,\n    \
    SYSTEM_USER AS sy,\n    current_database() AS db\n   FROM t;";

const B3: &str = " SELECT CURRENT_DATE AS \"current_date\",\n    USER AS \"user\",\n    \
    CURRENT_SCHEMA AS \"current_schema\",\n    LOCALTIME(1) AS \"localtime\"\n   FROM t;";

#[test]
fn a_sql_value_function_reads_back_as_its_keyword() {
    let dir = common::tmp_base().join(format!("spg-e2e-sql-value-fns-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("spg.db");
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&db)
        .with_pgwire()
        .spawn();
    let child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE TABLE t (k int)",
        "CREATE VIEW b1 AS SELECT current_date AS d, current_time AS t1, \
         current_timestamp AS ts, localtime AS lt, localtimestamp AS lts, \
         current_time(2) AS t2, current_timestamp(3) AS ts3, localtime(1) AS lt1, \
         localtimestamp(0) AS lts0 FROM t",
        "CREATE VIEW b2 AS SELECT current_user AS cu, session_user AS su, user AS u, \
         current_role AS cr, current_catalog AS cc, current_schema AS cs, \
         system_user AS sy, current_database() AS db FROM t",
        "CREATE VIEW b3 AS SELECT current_date, user, current_schema, localtime(1) FROM t",
    ] {
        run(&mut s, sql);
    }
    let defs = |s: &mut TcpStream| {
        ["b1", "b2", "b3"].map(|v| rows(s, &format!("SELECT pg_get_viewdef('{v}')")).join(""))
    };
    assert_eq!(defs(&mut s), [B1, B2, B3]);
    assert_eq!(
        rows(
            &mut s,
            "SELECT user = current_user, current_time(0) IS NOT NULL"
        ),
        ["t|t"]
    );
    // quoted, the same words are columns
    run(
        &mut s,
        "CREATE TABLE q (\"user\" text, \"current_date\" int)",
    );
    run(&mut s, "INSERT INTO q VALUES ('u1', 7)");
    assert_eq!(
        rows(&mut s, "SELECT \"user\", \"current_date\" FROM q"),
        ["u1|7"]
    );
    drop(s);
    drop(child);
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&db)
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    assert_eq!(defs(&mut s), [B1, B2, B3], "after a restart");
}
