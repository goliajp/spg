//! 9.2.0 — UPDATE and DELETE … WHERE CURRENT OF a cursor, a syntax error
//! before. Expected values are PostgreSQL 18.6's.

use std::net::TcpStream;

use crate::e2e_canned_audit_round320::tag;
use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

fn fill(s: &mut TcpStream) {
    for sql in [
        "CREATE TABLE ct (a int PRIMARY KEY, b text)",
        "INSERT INTO ct VALUES (1, 'x'), (2, 'y'), (3, 'z')",
        "CREATE TABLE cu (z int)",
        "INSERT INTO cu VALUES (1), (1)",
        "CREATE TABLE cp (k int, v int) PARTITION BY LIST (k)",
        "CREATE TABLE cp1 PARTITION OF cp FOR VALUES IN (1)",
        "CREATE TABLE cp2 PARTITION OF cp FOR VALUES IN (2)",
        "INSERT INTO cp VALUES (1, 1), (2, 2)",
        "CREATE VIEW cv AS SELECT * FROM ct",
    ] {
        ok(s, sql);
    }
}

#[test]
fn the_row_a_cursor_is_on() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    fill(&mut s);
    for (query, steps) in [
        (
            "SELECT * FROM ct ORDER BY a",
            &[
                ("FETCH c", "1"),
                (
                    "UPDATE ct SET b = b || '!' WHERE CURRENT OF c RETURNING b",
                    "x!",
                ),
                // the row this transaction made of it
                (
                    "UPDATE ct SET b = b || '?' WHERE CURRENT OF c RETURNING b",
                    "x!?",
                ),
                (
                    "DELETE FROM ONLY ct AS q WHERE CURRENT OF c RETURNING q.a",
                    "1",
                ),
                ("DELETE FROM ct WHERE CURRENT OF c RETURNING a", ""),
                ("INSERT INTO ct VALUES (1, 'n')", ""),
                ("DELETE FROM ct WHERE CURRENT OF c RETURNING a", ""),
                ("FETCH c", "2"),
            ][..],
        ),
        (
            "SELECT a FROM ct",
            &[
                ("FETCH 2 FROM c", "1,2"),
                ("FETCH PRIOR FROM c", "1"),
                ("DELETE FROM ct WHERE CURRENT OF c RETURNING a", "1"),
                ("FETCH NEXT FROM c", "2"),
                ("UPDATE ct SET a = 9 WHERE CURRENT OF c RETURNING b", "y"),
            ],
        ),
        // a version a rollback took back is not the row
        (
            "SELECT * FROM cu ORDER BY z",
            &[
                ("FETCH c", "1"),
                ("SAVEPOINT s", ""),
                ("UPDATE cu SET z = 3 WHERE CURRENT OF c RETURNING z", "3"),
                ("ROLLBACK TO s", ""),
                (
                    "UPDATE cu SET z = z + 6 WHERE CURRENT OF c RETURNING z",
                    "7",
                ),
                (
                    "UPDATE cu SET z = z + 1 WHERE CURRENT OF c RETURNING z",
                    "8",
                ),
            ],
        ),
        // two rows alike: one of them
        (
            "SELECT * FROM cu",
            &[
                ("FETCH c", "1"),
                ("UPDATE cu SET z = 5 WHERE CURRENT OF c RETURNING z", "5"),
                ("SELECT string_agg(z::text, ',' ORDER BY z) FROM cu", "1,5"),
            ],
        ),
        (
            "SELECT z FROM cu, ct WHERE a = 3 FOR UPDATE OF cu",
            &[
                ("FETCH c", "1"),
                ("UPDATE cu SET z = 6 WHERE CURRENT OF c RETURNING z", "6"),
            ],
        ),
        (
            "SELECT a FROM ct WHERE a > 1 LIMIT 1 FOR UPDATE",
            &[
                ("MOVE c", ""),
                ("DELETE FROM ct WHERE CURRENT OF c RETURNING a", "2"),
            ],
        ),
        (
            "SELECT v FROM cp ORDER BY k",
            &[
                ("FETCH 2 FROM c", "1,2"),
                ("UPDATE cp SET v = 9 WHERE CURRENT OF c RETURNING k", "2"),
                ("DELETE FROM cp1 WHERE CURRENT OF c RETURNING k", ""),
                ("DELETE FROM cp2 WHERE CURRENT OF c RETURNING v", "9"),
            ],
        ),
    ] {
        ok(&mut s, "BEGIN");
        ok(&mut s, &format!("DECLARE c CURSOR FOR {query}"));
        for (sql, want) in steps {
            let got = if sql.starts_with("FETCH") {
                let rows = ok(&mut s, sql);
                let first = |r: &String| r.split('|').next().unwrap().to_string();
                rows.iter().map(first).collect::<Vec<_>>().join(",")
            } else {
                one(&mut s, sql)
            };
            assert_eq!(got, *want, "{query}: {sql}");
        }
        ok(&mut s, "ROLLBACK");
    }
}

/// What the cursor keeps of its rows is none of the client's.
#[test]
fn the_client_reads_its_columns_alone() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    fill(&mut s);
    for query in [
        "SELECT * FROM ct",
        "SELECT * FROM ct ORDER BY a",
        "SELECT ct FROM ct",
    ] {
        ok(&mut s, "BEGIN");
        ok(&mut s, &format!("DECLARE c CURSOR FOR {query}"));
        let want = if query.contains("ct FROM") {
            "(1,x)"
        } else {
            "1|x"
        };
        assert_eq!(ok(&mut s, "FETCH c"), [want], "{query}");
        ok(&mut s, "ROLLBACK");
    }
}

#[test]
fn what_postgresql_refuses() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    fill(&mut s);
    for (query, motion, sql, code, message) in [
        (
            "SELECT * FROM ct",
            "SELECT 1",
            "UPDATE ct SET a = 1 WHERE CURRENT OF c",
            "24000",
            "cursor \"c\" is not positioned on a row",
        ),
        (
            "SELECT * FROM ct",
            "FETCH ALL FROM c",
            "DELETE FROM ct WHERE CURRENT OF c",
            "24000",
            "cursor \"c\" is not positioned on a row",
        ),
        (
            "SELECT * FROM ct",
            "SELECT 1",
            "DELETE FROM ct WHERE CURRENT OF nosuch",
            "34000",
            "cursor \"nosuch\" does not exist",
        ),
        (
            "SELECT count(*) FROM ct",
            "FETCH c",
            "DELETE FROM ct WHERE CURRENT OF c",
            "24000",
            "cursor \"c\" is not a simply updatable scan of table \"ct\"",
        ),
        (
            "SELECT DISTINCT a FROM ct",
            "FETCH c",
            "DELETE FROM ct WHERE CURRENT OF c",
            "24000",
            "cursor \"c\" is not a simply updatable scan of table \"ct\"",
        ),
        (
            "SELECT * FROM cu",
            "FETCH c",
            "DELETE FROM ct WHERE CURRENT OF c",
            "24000",
            "cursor \"c\" is not a simply updatable scan of table \"ct\"",
        ),
        (
            "SELECT * FROM cu, ct",
            "FETCH c",
            "DELETE FROM cu WHERE CURRENT OF c",
            "24000",
            "cursor \"c\" is not a simply updatable scan of table \"cu\"",
        ),
        (
            "SELECT * FROM cu, ct FOR UPDATE OF cu",
            "FETCH c",
            "DELETE FROM ct WHERE CURRENT OF c",
            "24000",
            "cursor \"c\" does not have a FOR UPDATE/SHARE reference to table \"ct\"",
        ),
        (
            "SELECT * FROM ct x, ct y FOR UPDATE",
            "FETCH c",
            "DELETE FROM ct WHERE CURRENT OF c",
            "24000",
            "cursor \"c\" has multiple FOR UPDATE/SHARE references to table \"ct\"",
        ),
        (
            "SELECT * FROM ct",
            "FETCH c",
            "DELETE FROM cv WHERE CURRENT OF c",
            "0A000",
            "WHERE CURRENT OF on a view is not implemented",
        ),
        (
            "SELECT * FROM ct",
            "FETCH c",
            "DELETE FROM ct WHERE CURRENT OF c AND a = 1",
            "42601",
            "syntax error at or near \"AND\"",
        ),
    ] {
        ok(&mut s, "BEGIN");
        ok(&mut s, &format!("DECLARE c CURSOR FOR {query}"));
        ok(&mut s, motion);
        let e = refused(&mut s, sql);
        assert_eq!(
            (e.0.as_str(), e.1.as_str()),
            (code, message),
            "{query}: {sql}"
        );
        // the block has failed
        assert_eq!(refused(&mut s, "SELECT 1").0, "25P02", "{query}: {sql}");
        ok(&mut s, "ROLLBACK");
    }
    ok(&mut s, "DECLARE h CURSOR WITH HOLD FOR SELECT * FROM ct");
    ok(&mut s, "FETCH h");
    let e = refused(&mut s, "DELETE FROM ct WHERE CURRENT OF h");
    assert_eq!(e.1, "cursor \"h\" is held from a previous transaction");
}

/// Logged as rows, as statements (a CREATE TABLE in the transaction), and
/// from a routine.
#[test]
fn it_outlives_a_crash() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    fill(&mut s);
    for first in ["SELECT 1", "CREATE TABLE made (a int)"] {
        ok(&mut s, "BEGIN");
        ok(&mut s, first);
        ok(&mut s, "DECLARE c CURSOR FOR SELECT * FROM ct ORDER BY a");
        ok(&mut s, "MOVE 2 FROM c");
        ok(
            &mut s,
            "/* c */ UPDATE ct SET b = b || '1' WHERE CURRENT OF c",
        );
        ok(&mut s, "MOVE c");
        ok(&mut s, "UPDATE ct SET b = b || '2' WHERE CURRENT OF c");
        ok(&mut s, "COMMIT");
    }
    assert_eq!(
        tag(
            &mut s,
            "DO $$ DECLARE c CURSOR (n int) FOR SELECT * FROM ct WHERE a >= n ORDER BY a FOR UPDATE; \
             BEGIN FOR r IN c(2) LOOP UPDATE ct SET a = r.a * 10 WHERE CURRENT OF c; \
             IF r.a = 3 THEN DELETE FROM ct WHERE CURRENT OF c; END IF; END LOOP; END $$"
        ),
        "DO"
    );
    let child = across_restarts(&dir, child, |s| {
        assert_eq!(
            one(s, "SELECT string_agg(a || b, ',' ORDER BY a) FROM ct"),
            "1x,20y11"
        );
    });
    let _guard = crate::common::ChildGuard(child);
}
