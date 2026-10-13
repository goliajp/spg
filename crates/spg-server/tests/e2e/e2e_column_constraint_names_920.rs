//! 9.2.0 — `CONSTRAINT name` on a column names the constraint that
//! follows it: CHECK, NOT NULL, UNIQUE and PRIMARY KEY, in CREATE TABLE
//! and ADD COLUMN, kept across a restart; two CHECKs on one column are two
//! constraints. SPG dropped every such name for a generated one, so a
//! violation reported `t2_a_check` where PostgreSQL 18.6 reports `ck2`,
//! and a dump renamed the constraints. Expected values are PostgreSQL's.

use std::io::Write;
use std::net::TcpStream;

use crate::e2e_copy_903::rows;
use crate::e2e_drop_column_920::{across_restarts, err, start};
use crate::e2e_table_locks_920::{msg, ok, unique_dir};

const CONSTRAINTS: &str = "SELECT conrelid::regclass, conname, contype, pg_get_constraintdef(oid) FROM pg_constraint WHERE conrelid IN ('t2'::regclass, 't3'::regclass) ORDER BY 1, 2";

const WANT: &str = "t2|ce|c|CHECK ((e <> 0))\nt2|ck2|c|CHECK ((a > 0))\nt2|nn|n|NOT NULL b\nt2|nnf|n|NOT NULL f\nt2|u1|u|UNIQUE (c)\nt2|ue|u|UNIQUE (e)\nt3|c3|c|CHECK ((d > 0))\nt3|c4|c|CHECK ((d < 9))\nt3|p3|p|PRIMARY KEY (id)\nt3|t3_id_not_null|n|NOT NULL id\n";

#[test]
fn a_column_constraint_keeps_its_name() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t2 (a int CONSTRAINT ck2 CHECK (a > 0), b int CONSTRAINT nn NOT NULL, c int CONSTRAINT u1 UNIQUE)",
        "CREATE TABLE t3 (id int CONSTRAINT p3 PRIMARY KEY, d int CONSTRAINT c3 CHECK (d > 0) CONSTRAINT c4 CHECK (d < 9))",
        "ALTER TABLE t2 ADD COLUMN e int CONSTRAINT ce CHECK (e <> 0) CONSTRAINT ue UNIQUE",
        "ALTER TABLE t2 ADD COLUMN f int CONSTRAINT nnf NOT NULL DEFAULT 1",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(rows(&mut s, CONSTRAINTS), WANT);
    assert_eq!(
        rows(
            &mut s,
            "SELECT indexrelid::regclass FROM pg_index WHERE indrelid IN ('t2'::regclass, 't3'::regclass) ORDER BY 1"
        ),
        "u1\np3\nue\n"
    );
    for (sql, want) in [
        (
            "INSERT INTO t2 VALUES (-1, 1, 1)",
            "new row for relation \"t2\" violates check constraint \"ck2\"",
        ),
        (
            "INSERT INTO t3 VALUES (1, 5), (1, 6)",
            "duplicate key value violates unique constraint \"p3\"",
        ),
        (
            "INSERT INTO t3 VALUES (2, 10)",
            "new row for relation \"t3\" violates check constraint \"c4\"",
        ),
    ] {
        assert!(err(&mut s, sql).contains(want), "{sql}");
    }
    drop(s);
    let mut child = across_restarts(&dir, child, |s| assert_eq!(rows(s, CONSTRAINTS), WANT));
    let _ = child.kill();
    let _ = child.wait();
}

/// Run `sql` through Parse, Bind and Execute, as a prepared statement is.
fn prepared(s: &mut TcpStream, sql: &str) {
    let frame = |ty: u8, body: &[u8]| {
        let mut out = vec![ty];
        out.extend_from_slice(&((body.len() + 4) as u32).to_be_bytes());
        out.extend_from_slice(body);
        out
    };
    let mut parse = vec![0];
    parse.extend_from_slice(sql.as_bytes());
    parse.extend_from_slice(&[0, 0, 0]);
    let mut out = frame(b'P', &parse);
    out.extend(frame(b'B', &[0, 0, 0, 0, 0, 0, 0, 0]));
    out.extend(frame(b'E', &[0, 0, 0, 0, 0]));
    out.extend(frame(b'S', &[]));
    s.write_all(&out).unwrap();
    loop {
        let (ty, body) = msg(s);
        assert_ne!(ty, b'E', "{sql}: {}", String::from_utf8_lossy(&body));
        if ty == b'Z' {
            return;
        }
    }
}

/// A prepared CREATE TABLE reaches the WAL as text; its names survive it.
#[test]
fn a_prepared_definition_keeps_its_names_across_a_restart() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    prepared(
        &mut s,
        "CREATE TABLE tp (id int CONSTRAINT pp PRIMARY KEY, b int CONSTRAINT nb NOT NULL, c int CONSTRAINT cc CHECK (c > 0))",
    );
    let want = "pp|p\nnb|n\ntp_id_not_null|n\ncc|c\n";
    let sql = "SELECT conname, contype FROM pg_constraint WHERE conrelid = 'tp'::regclass ORDER BY contype DESC, conname";
    assert_eq!(rows(&mut s, sql), want);
    drop(s);
    let mut child = across_restarts(&dir, child, |s| assert_eq!(rows(s, sql), want));
    let _ = child.kill();
    let _ = child.wait();
}
