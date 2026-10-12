//! 9.2.0 — a SELECT over a join that calls a function whose body writes
//! runs the call once for each joined row, as on PostgreSQL 18.6; SPG
//! refused it. An output the sort does not need is evaluated after the
//! sort, on the rows its LIMIT reads (OFFSET ones included), on one FROM
//! item too.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_joined_row_calls_a_writing_function_once() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE k (id int, v text)",
        "CREATE TABLE j (id int, w int)",
        "CREATE TABLE log (id int)",
        "INSERT INTO k VALUES (1, 'a'), (2, 'b'), (3, 'c')",
        "INSERT INTO j VALUES (1, 10), (3, 30), (4, 40)",
        "CREATE FUNCTION addk(x int) RETURNS int LANGUAGE plpgsql AS \
         $$ BEGIN INSERT INTO log VALUES (x); RETURN x * 100; END $$",
        "CREATE FUNCTION boom(x int) RETURNS int LANGUAGE plpgsql AS \
         $$ BEGIN INSERT INTO log VALUES (x); IF x = 3 THEN RAISE EXCEPTION 'b3'; END IF; \
         RETURN x; END $$",
    ] {
        ok(&mut s, sql);
    }
    // each statement, what it answers and how many calls it made
    for (sql, want, calls) in [
        (
            "SELECT k.id, j.w, addk(j.id) FROM k JOIN j ON j.id = k.id ORDER BY 1",
            "1|10|100\n3|30|300\n",
            2,
        ),
        (
            "SELECT id, addk(id) FROM k JOIN j USING (id) ORDER BY 1",
            "1|100\n3|300\n",
            2,
        ),
        (
            "SELECT k.id, addk(k.id) FROM k, j WHERE j.id = k.id AND j.w > 10",
            "3|300\n",
            1,
        ),
        (
            "SELECT k.id, addk(k.id) FROM k LEFT JOIN j ON j.id = k.id ORDER BY 1",
            "1|100\n2|200\n3|300\n",
            3,
        ),
        (
            "SELECT k.v, addk(j.w) AS r FROM k JOIN j ON j.id = k.id WHERE j.w > 100",
            "",
            0,
        ),
        (
            "SELECT k.v, addk(j.w) AS r FROM k JOIN j ON j.id = k.id ORDER BY r DESC",
            "c|3000\na|1000\n",
            2,
        ),
        (
            "SELECT j.w, count(*) FROM k JOIN j ON j.id = k.id GROUP BY j.w, addk(j.id) ORDER BY 1",
            "10|1\n30|1\n",
            2,
        ),
        (
            "SELECT k.v, addk(j.id) FROM k JOIN j ON j.id = k.id ORDER BY k.v LIMIT 1",
            "a|100\n",
            1,
        ),
        (
            "SELECT k.v, addk(j.id) FROM k JOIN j ON j.id = k.id ORDER BY 1 DESC LIMIT 1 OFFSET 1",
            "a|100\n",
            2,
        ),
        (
            "SELECT v, addk(id) FROM k ORDER BY v DESC LIMIT 1",
            "c|300\n",
            1,
        ),
        ("SELECT addk(id) FROM k LIMIT 1 OFFSET 1", "200\n", 2),
    ] {
        let before: i64 = rows(&mut s, "SELECT count(*) FROM log")
            .trim()
            .parse()
            .unwrap();
        assert_eq!(rows(&mut s, sql), want, "{sql}");
        let after: i64 = rows(&mut s, "SELECT count(*) FROM log")
            .trim()
            .parse()
            .unwrap();
        assert_eq!(after - before, calls, "{sql}");
    }
    // a call that fails takes back the calls before it
    let before = rows(&mut s, "SELECT count(*) FROM log");
    let r = crate::e2e_copy_903::run(
        &mut s,
        "SELECT k.id, boom(k.id) FROM k JOIN j ON j.id = k.id ORDER BY 1",
        "",
    );
    assert_eq!(r.error.as_deref(), Some("P0001: b3"));
    assert_eq!(rows(&mut s, "SELECT count(*) FROM log"), before);
    child.kill().unwrap();
    child.wait().unwrap();
}
