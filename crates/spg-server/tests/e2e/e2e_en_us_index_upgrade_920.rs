//! 9.2.0 — text indexes an older release built under en_US answer in
//! this release's order.
//!
//! 9.2.0 changed the en_US.utf8 sort key for strings where symbols run
//! into a letter (`'!$c' < '$!C'` is now false, as in PostgreSQL 18.6),
//! and a locale-collated B-tree stores those sort keys. A data directory
//! written by 9.1.0 holds 9.1.0's keys in its image; they must not answer
//! a range scan, an ordered index scan or a uniqueness check. The
//! fixtures are what the released 9.1.0 image left after SIGKILL, with
//! the database collation en_US.utf8:
//!
//! ```text
//!   CREATE TABLE coll (id int, v text);         CREATE INDEX coll_v ON coll (v)
//!   CREATE TABLE u (v text);                    CREATE UNIQUE INDEX u_v ON u (v)
//!   CREATE TABLE cc (v text COLLATE "en_US");   CREATE INDEX cc_v ON cc (v)
//!   rows: see the expected values below
//! ```
//!
//! `910-checkpoint` checkpointed after every row, `910-wal` never
//! checkpointed (everything comes back by replay), `910-mixed`
//! checkpointed before the last four `coll` rows and two `u` and `cc`
//! rows. Expected values are PostgreSQL 18.6's for the same statements.

use crate::e2e_comments_920::copy_dir;
use crate::e2e_drop_column_920::err;
use crate::e2e_table_locks_920::{connect, ok, spawn, unique_dir};
use std::net::TcpStream;
use std::path::Path;

const COLL_RANGE: &str = "$!C,!$c,$c,!$C,-$C,$C,€!c,!€C,12A,1!2a,1É,1!é";
const CC_RANGE: &str = "$c,!$C,-$C,$C,12A,1!2a";
const U_AFTER: &str = "$!C,!$c,$c,!$C,-$C,$C,12A,1!2a";

fn rows(s: &mut TcpStream, sql: &str) -> String {
    ok(s, sql).join(",")
}

fn plan(s: &mut TcpStream, sql: &str) -> String {
    rows(s, &format!("EXPLAIN (COSTS OFF) {sql}"))
}

fn check_order(s: &mut TcpStream, case: &str, u_want: &str) {
    for (table, index, want) in [
        ("coll", "coll_v", COLL_RANGE),
        ("cc", "cc_v", CC_RANGE),
        ("u", "u_v", u_want),
    ] {
        let sql = format!("SELECT v FROM {table} WHERE v > '!$<C{{' ORDER BY v");
        // the index is what answers, not a sort over a scan
        let p = plan(s, &sql);
        assert!(p.contains(&format!(" using {index} on ")), "{case}: {p}");
        assert_eq!(rows(s, &sql), want, "{case}: {sql}");
    }
    let eq = "SELECT v FROM coll WHERE v = '$!c'";
    let p = plan(s, eq);
    assert!(p.contains(" using coll_v on "), "{case}: {p}");
    assert_eq!(rows(s, eq), "$!c", "{case}");
    assert_eq!(
        rows(
            s,
            "SELECT v FROM coll WHERE v BETWEEN '$!c' AND '$C' ORDER BY v"
        ),
        "$!c,$!c©],$-c,!$<C{,$!C,!$c,$c,!$C,-$C,$C",
        "{case}"
    );
    assert_eq!(
        rows(s, "SELECT v FROM coll ORDER BY v DESC LIMIT 4"),
        "1!é,1É,1!2a,12A",
        "{case}"
    );
}

#[test]
fn en_us_indexes_an_older_release_built_answer_in_the_new_order() {
    let fixtures =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../xtests/upgrade-fixtures/en-us-symbols");
    for case in ["910-checkpoint", "910-wal", "910-mixed"] {
        let dir = unique_dir();
        copy_dir(&fixtures.join(case), &dir);
        let (mut child, addr) = spawn(&dir);
        let mut s = connect(&addr);
        check_order(&mut s, case, CC_RANGE);
        // the unique index still knows every stored value, and only those
        for dup in ["!$C", "$!c", "$!c©]"] {
            let e = err(&mut s, &format!("INSERT INTO u VALUES ('{dup}')"));
            assert!(
                e.contains("duplicate key value violates unique constraint \"u_v\""),
                "{case}: {dup}: {e}"
            );
        }
        ok(&mut s, "INSERT INTO u VALUES ('!$c'), ('$!C')");
        ok(
            &mut s,
            "INSERT INTO u VALUES ('!$C') ON CONFLICT (v) DO NOTHING",
        );
        check_order(&mut s, case, U_AFTER);
        // and the image this release writes reads back the same
        ok(&mut s, "CHECKPOINT");
        child.kill().unwrap();
        child.wait().unwrap();
        let (mut child, addr) = spawn(&dir);
        let mut s = connect(&addr);
        check_order(&mut s, case, U_AFTER);
        child.kill().unwrap();
        child.wait().unwrap();
    }
}
