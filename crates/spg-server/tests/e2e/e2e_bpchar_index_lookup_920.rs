//! 9.2.0 — an index on a `char(n)` column finds the rows a scan finds.
//!
//! A `char(n)` value is stored blank-padded. Under a locale collation
//! (the published image's database is `en_US.utf8`) its index keyed the
//! padded text while a probe keyed the literal as written, so after
//! `CREATE INDEX` the lookup `c = 'ab'` found no row, and neither did IN
//! lists, `= ANY`, range bounds, a primary key, UPDATE, DELETE or a join
//! driven into the index. Each case runs on a byte-order database and on
//! a locale one, and the locale database's lookups again after a
//! checkpoint and a restart. Expected values are PostgreSQL 18.6's.

use crate::e2e_collations_920::start_locale;
use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{connect, ok, unique_dir};
use std::net::TcpStream;

fn keys(s: &mut TcpStream, table: &str, w: &str) -> String {
    one(
        s,
        &format!(
            "SELECT coalesce(string_agg(k::text, ',' ORDER BY k), '-') FROM {table} WHERE {w}"
        ),
    )
}

fn lookups(s: &mut TcpStream, locale: bool) {
    let tag = if locale { "en_US.utf8" } else { "C" };
    ok(s, "CREATE TABLE ci (k int, c char(5))");
    ok(
        s,
        "INSERT INTO ci VALUES (1, 'ab'), (2, 'cd'), (3, 'ab   '), (4, 'abc')",
    );
    assert_eq!(keys(s, "ci", "c = 'ab'"), "1,3", "{tag}: before the index");
    ok(s, "CREATE INDEX ci_c ON ci (c)");
    let reads = [
        ("c = 'ab'", "1,3"),
        ("c = 'ab   '", "1,3"),
        ("c = 'ab       '", "1,3"),
        ("c = 'ab'::char(2)", "1,3"),
        ("c = 'ab '::varchar", "1,3"),
        ("c IN ('ab', 'cd')", "1,2,3"),
        ("c IN ('ab  ', 'cd ')", "1,2,3"),
        ("c = ANY (ARRAY['ab', 'cd'])", "1,2,3"),
        ("c = ANY ('{ab,cd}'::char(5)[])", "1,2,3"),
        ("c < 'ac'", "1,3,4"),
        ("c <= 'ab'", "1,3"),
        ("c > 'ab'", "2,4"),
        ("c >= 'ab'", "1,2,3,4"),
        ("c BETWEEN 'ab' AND 'abc'", "1,3,4"),
        ("c BETWEEN 'aa' AND 'ab'", "1,3"),
        ("c LIKE 'ab%'", "1,3,4"),
    ];
    for (w, want) in reads {
        assert_eq!(keys(s, "ci", w), want, "{tag}: {w}");
    }
    ok(
        s,
        "PREPARE pt(text) AS SELECT count(*) FROM ci WHERE c = $1",
    );
    assert_eq!(one(s, "EXECUTE pt('ab')"), "2", "{tag}: text parameter");
    // a text value keeps its trailing blanks, so it matches no char(n) value;
    // on the locale database the scan itself still ignores them
    if !locale {
        assert_eq!(one(s, "EXECUTE pt('ab  ')"), "0", "{tag}: text parameter");
    }
    ok(s, "UPDATE ci SET c = 'cd' WHERE c = 'ab'");
    assert_eq!(keys(s, "ci", "c = 'cd'"), "1,2,3", "{tag}: after UPDATE");
    ok(s, "UPDATE ci SET c = 'xy' WHERE k = 2");
    assert_eq!(keys(s, "ci", "c = 'xy'"), "2", "{tag}");
    assert_eq!(keys(s, "ci", "c = 'cd'"), "1,3", "{tag}");
    ok(s, "DELETE FROM ci WHERE c = 'cd'");
    assert_eq!(keys(s, "ci", "true"), "2,4", "{tag}: after DELETE");

    ok(s, "CREATE TABLE cu (c char(4) PRIMARY KEY, v int)");
    ok(s, "INSERT INTO cu VALUES ('a', 1), ('bb', 2)");
    assert_eq!(
        one(s, "SELECT v FROM cu WHERE c = 'a'"),
        "1",
        "{tag}: primary key"
    );
    assert_eq!(one(s, "SELECT v FROM cu WHERE c = 'bb  '"), "2", "{tag}");
    assert!(
        err(s, "INSERT INTO cu VALUES ('a  ', 3)").starts_with("23505"),
        "{tag}"
    );
    ok(
        s,
        "INSERT INTO cu VALUES ('a', 3) ON CONFLICT (c) DO UPDATE SET v = 9",
    );
    assert_eq!(
        one(s, "SELECT v FROM cu WHERE c = 'a'"),
        "9",
        "{tag}: ON CONFLICT"
    );
    assert_eq!(one(s, "SELECT count(*) FROM cu"), "2", "{tag}");
    assert_eq!(one(s, "SELECT v FROM cu WHERE c = 'a   '"), "9", "{tag}");
    assert_eq!(
        one(s, "SELECT v FROM cu WHERE c = 'a'::char(4)"),
        "9",
        "{tag}"
    );

    // a unique index, a plain one and none, each found by the literal as
    // written and padded
    for (t, index) in [
        ("cq", "CREATE UNIQUE INDEX cq_c ON cq (c)"),
        ("cx", "CREATE INDEX cx_c ON cx (c)"),
        ("cn", ""),
    ] {
        ok(s, &format!("CREATE TABLE {t} (c char(4), v int)"));
        if !index.is_empty() {
            ok(s, index);
        }
        ok(s, &format!("INSERT INTO {t} VALUES ('a', 9), ('b', 1)"));
        for w in ["c = 'a'", "c = 'a   '"] {
            let sql = format!("SELECT count(*) FROM {t} WHERE {w}");
            assert_eq!(one(s, &sql), "1", "{tag}: {sql}");
        }
    }

    // an index made before its rows, and one with a char(n) part
    ok(s, "CREATE TABLE cm (k int, a int, c char(5))");
    ok(s, "CREATE INDEX cm_c ON cm (c)");
    ok(s, "CREATE INDEX cm_ac ON cm (a, c)");
    ok(
        s,
        "INSERT INTO cm VALUES (1, 1, 'ab'), (2, 1, 'cd'), (3, 2, 'ab')",
    );
    assert_eq!(keys(s, "cm", "c = 'ab'"), "1,3", "{tag}: index before rows");
    assert_eq!(
        keys(s, "cm", "a = 1 AND c = 'ab'"),
        "1",
        "{tag}: two-column index"
    );
    assert_eq!(keys(s, "cm", "a = 1 AND c IN ('ab', 'cd')"), "1,2", "{tag}");

    // a text value keeps its blanks against char(n); a char(n) one does not
    ok(s, "CREATE TABLE cj (k int, c char(3))");
    ok(s, "INSERT INTO cj VALUES (1, 'x'), (2, 'y')");
    ok(s, "CREATE TABLE cj2 (c text)");
    ok(s, "INSERT INTO cj2 VALUES ('x'), ('y ')");
    ok(s, "CREATE INDEX cj_c ON cj (c)");
    assert_eq!(
        keys(s, "cj JOIN cj2 ON cj.c = cj2.c", "true"),
        "1",
        "{tag}: join on text"
    );
    assert_eq!(
        keys(s, "cj JOIN cj2 ON cj.c = cj2.c::char(3)", "true"),
        "1,2",
        "{tag}: join on char"
    );
}

#[test]
fn an_index_on_a_char_column_finds_what_a_scan_finds() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    lookups(&mut s, false);
    let _ = child.kill();
    let _ = child.wait();

    let dir = unique_dir();
    let (mut child, addr) = start_locale(&dir);
    let mut s = connect(&addr);
    lookups(&mut s, true);
    // the locale index is rebuilt from the rows after a checkpoint and a restart
    ok(&mut s, "CHECKPOINT");
    let _ = child.kill();
    let _ = child.wait();
    let (mut child, addr) = start_locale(&dir);
    let mut s = connect(&addr);
    assert_eq!(keys(&mut s, "cm", "c = 'ab'"), "1,3", "after restart");
    assert_eq!(
        one(&mut s, "SELECT v FROM cu WHERE c = 'a'"),
        "9",
        "after restart"
    );
    for t in ["cq", "cx", "cn"] {
        for w in ["c = 'a'", "c = 'a   '"] {
            let sql = format!("SELECT count(*) FROM {t} WHERE {w}");
            assert_eq!(one(&mut s, &sql), "1", "after restart: {sql}");
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}
