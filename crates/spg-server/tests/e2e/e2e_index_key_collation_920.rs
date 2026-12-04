//! 9.2.0 — an index key's own `COLLATE` orders its entries, and the
//! planner reads the index only for the order it holds.
//!
//! `CREATE INDEX i ON t (a COLLATE "C")` on a column that compares by a
//! locale was built under the column's collation and then used for
//! `ORDER BY a COLLATE "C"`, which answered the locale's order; a locale
//! name on a key (`"en_US"`, `"en-x-icu"`) was refused, and
//! `pg_index.indcollation` read 100 for every text key. Expected values
//! are PostgreSQL 18.6's for the same statements.

use crate::e2e_comments_920::copy_dir;
use crate::e2e_table_locks_920::{connect, err_detail, ok, spawn, unique_dir};
use std::net::TcpStream;
use std::path::Path;

fn rows(s: &mut TcpStream, sql: &str) -> String {
    ok(s, sql).join(",")
}

fn plan(s: &mut TcpStream, sql: &str) -> String {
    rows(s, &format!("EXPLAIN (COSTS OFF) {sql}"))
}

/// `sql` answers `want`, through `index` when one is named, else not
/// through any of `ck`'s keys that declare a collation.
fn check(s: &mut TcpStream, sql: &str, index: Option<&str>, want: &str) {
    assert_eq!(rows(s, sql), want, "{sql}");
    let p = plan(s, sql);
    match index {
        Some(i) => assert!(p.contains(&format!(" using {i} on ")), "{sql}: {p}"),
        None => assert!(
            !["ck_ac", "ck_be", "ck_bi"].iter().any(|i| p.contains(i)),
            "{sql}: {p}"
        ),
    }
}

fn check_ck(s: &mut TcpStream) {
    ok(s, "SET enable_seqscan = off");
    let c_desc = "SELECT a FROM ck ORDER BY a COLLATE \"C\" DESC";
    check(s, c_desc, Some("ck_ac"), "z,b,a,Z,B,A");
    let c_top = "SELECT a FROM ck ORDER BY a COLLATE \"C\" LIMIT 3";
    check(s, c_top, Some("ck_ac"), "A,B,Z");
    check(s, "SELECT a FROM ck ORDER BY a", None, "a,A,b,B,z,Z");
    check(s, "SELECT a FROM ck WHERE a < 'b' ORDER BY a", None, "a,A");
    let en = "SELECT b FROM ck ORDER BY b COLLATE \"en_US\"";
    check(s, en, Some("ck_be"), "a,A,b,B,z,Z");
    check(s, "SELECT b FROM ck ORDER BY b", None, "A,B,Z,a,b,z");
    check(
        s,
        "SELECT b FROM ck WHERE b < 'a' ORDER BY b",
        None,
        "A,B,Z",
    );
    let icu = "SELECT b FROM ck ORDER BY b COLLATE \"en-x-icu\" LIMIT 2";
    check(s, icu, Some("ck_bi"), "a,A");
    ok(s, "RESET enable_seqscan");
}

#[test]
fn an_index_key_collation_orders_the_index_and_only_that_order_reads_it() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    for sql in [
        "CREATE TABLE ck (id int PRIMARY KEY, a text COLLATE \"en_US\", b text COLLATE \"C\")",
        "INSERT INTO ck VALUES (1, 'b', 'b'), (2, 'A', 'A'), (3, 'a', 'a'), (4, 'B', 'B'), \
         (5, 'Z', 'Z'), (6, 'z', 'z')",
        "CREATE INDEX ck_ac ON ck (a COLLATE \"C\" DESC)",
        "CREATE INDEX ck_be ON ck (b COLLATE \"en_US\")",
        "CREATE INDEX ck_bi ON ck (b COLLATE \"en-x-icu\")",
        // the columns' own indexes, which a COLLATE that orders otherwise must not walk
        "CREATE INDEX ck_a ON ck (a)",
        "CREATE INDEX ck_b ON ck (b)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(
            &mut s,
            "SELECT c.relname, i.indcollation::text, pg_get_indexdef(i.indexrelid) \
             FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid \
             WHERE i.indrelid = 'ck'::regclass ORDER BY 1"
        ),
        [
            "ck_a|12361|CREATE INDEX ck_a ON public.ck USING btree (a)",
            "ck_ac|950|CREATE INDEX ck_ac ON public.ck USING btree (a COLLATE \"C\" DESC)",
            "ck_b|950|CREATE INDEX ck_b ON public.ck USING btree (b)",
            "ck_be|12361|CREATE INDEX ck_be ON public.ck USING btree (b COLLATE \"en_US\")",
            "ck_bi|12505|CREATE INDEX ck_bi ON public.ck USING btree (b COLLATE \"en-x-icu\")",
            "ck_pkey|0|CREATE UNIQUE INDEX ck_pkey ON public.ck USING btree (id)",
        ]
    );
    check_ck(&mut s);
    // the keys follow a write that rewrites the rows
    ok(&mut s, "UPDATE ck SET a = a || 'x' WHERE id = 3");
    ok(&mut s, "DELETE FROM ck WHERE id = 1");
    ok(&mut s, "SET enable_seqscan = off");
    let c_asc = "SELECT a FROM ck ORDER BY a COLLATE \"C\"";
    check(&mut s, c_asc, Some("ck_ac"), "A,B,Z,ax,z");
    // a unique key compares under its own collation
    for sql in [
        "CREATE TABLE ku (a text COLLATE \"en_US\")",
        "CREATE UNIQUE INDEX ku_c ON ku (a COLLATE \"C\")",
        "INSERT INTO ku VALUES ('a'), ('A')",
        "CREATE TABLE ky (a text COLLATE \"C\")",
        "CREATE UNIQUE INDEX ky_e ON ky (a COLLATE \"en_US\")",
        "INSERT INTO ky VALUES ('a'), ('A')",
    ] {
        ok(&mut s, sql);
    }
    for (sql, index) in [
        ("INSERT INTO ku VALUES ('a')", "ku_c"),
        ("INSERT INTO ky VALUES ('A')", "ky_e"),
    ] {
        let want = format!("23505 duplicate key value violates unique constraint \"{index}\"");
        assert_eq!(err_detail(&mut s, sql).0, want, "{sql}");
    }
    assert_eq!(
        err_detail(
            &mut s,
            "CREATE INDEX ck_bad ON ck (a COLLATE \"no_such_coll\")"
        )
        .0,
        "42704 collation \"no_such_coll\" for encoding \"UTF8\" does not exist"
    );
    assert_eq!(
        err_detail(&mut s, "CREATE INDEX ck_int ON ck (id COLLATE \"C\")").0,
        "42804 collations are not supported by type integer"
    );
    // the keys are built again when the data is opened
    ok(&mut s, "UPDATE ck SET a = 'a' WHERE id = 3");
    ok(&mut s, "INSERT INTO ck VALUES (1, 'b', 'b')");
    ok(&mut s, "CHECKPOINT");
    child.kill().unwrap();
    child.wait().unwrap();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    check_ck(&mut s);
    child.kill().unwrap();
    child.wait().unwrap();
}

/// What the released 9.1.0 image left after SIGKILL, database collation
/// en_US.utf8:
///
/// ```text
///   CREATE TABLE ck2 (id int, a text);              CREATE INDEX ck2_c ON ck2 (a COLLATE "C")
///   CREATE TABLE cc (id int, a text COLLATE "C");   CREATE INDEX cc_d ON cc (a COLLATE "default")
///   rows 'b', 'A', 'a', 'B', then 'Z', 'z' in both
/// ```
///
/// 9.1.0 keyed both by the column's collation, so the trees in its image
/// hold the wrong order for the key. `910-checkpoint` checkpointed after
/// every row, `910-wal` never did, `910-mixed` before the last two.
#[test]
fn index_key_collations_an_older_release_built_answer_in_the_key_order() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/index-key-collation");
    for case in ["910-checkpoint", "910-wal", "910-mixed"] {
        let dir = unique_dir();
        copy_dir(&fixtures.join(case), &dir);
        let (mut child, addr) = spawn(&dir);
        let mut s = connect(&addr);
        assert_eq!(
            ok(
                &mut s,
                "SELECT c.relname, i.indcollation::text FROM pg_index i \
                 JOIN pg_class c ON c.oid = i.indexrelid \
                 WHERE c.relname IN ('ck2_c', 'cc_d') ORDER BY 1"
            ),
            ["cc_d|100", "ck2_c|950"],
            "{case}"
        );
        ok(&mut s, "SET enable_seqscan = off");
        for (sql, index, want) in [
            (
                "SELECT a FROM ck2 ORDER BY a COLLATE \"C\"",
                "ck2_c",
                "A,B,Z,a,b,z",
            ),
            (
                "SELECT a FROM ck2 ORDER BY a COLLATE \"C\" DESC LIMIT 2",
                "ck2_c",
                "z,b",
            ),
            (
                "SELECT a FROM cc ORDER BY a COLLATE \"default\"",
                "cc_d",
                "a,A,b,B,z,Z",
            ),
        ] {
            let p = plan(&mut s, sql);
            assert!(p.contains(&format!(" using {index} on ")), "{case}: {p}");
            assert_eq!(rows(&mut s, sql), want, "{case}: {sql}");
        }
        for (sql, want) in [
            ("SELECT a FROM ck2 ORDER BY a", "a,A,b,B,z,Z"),
            ("SELECT a FROM ck2 WHERE a < 'b' ORDER BY a", "a,A"),
            ("SELECT a FROM ck2 WHERE a = 'Z'", "Z"),
            ("SELECT a FROM cc ORDER BY a", "A,B,Z,a,b,z"),
            ("SELECT a FROM cc WHERE a < 'a' ORDER BY a", "A,B,Z"),
        ] {
            assert_eq!(rows(&mut s, sql), want, "{case}: {sql}");
        }
        ok(&mut s, "INSERT INTO ck2 VALUES (7, 'c')");
        assert_eq!(
            rows(&mut s, "SELECT a FROM ck2 ORDER BY a COLLATE \"C\""),
            "A,B,Z,a,b,c,z",
            "{case}"
        );
        child.kill().unwrap();
        child.wait().unwrap();
    }
}
