//! 9.2.0 — a join whose tables share column names, as PostgreSQL 18.6
//! runs it. A qualified name was typed as the first table's column of the
//! name, so `sum(y.n)` and `WHERE y.b` were refused for `x.n` and `x.b`,
//! and a timestamptz compared as the other table's timestamp. `*` listed
//! the tables as the join ran them: with a condition on the second table
//! only, its columns came first, and `INSERT … SELECT *` stored them so.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_qualified_name_is_its_own_tables_column() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE ja (id int, b int, n varchar(5), o oid, j text, s int, d date)",
        "CREATE TABLE jb (id int, b bool, n int, o int, j jsonb, s text, d text)",
        "INSERT INTO ja VALUES (1, 1, '7', 1, 'x', 5, '2020-01-01')",
        "INSERT INTO jb VALUES (1, true, 70, 1, '[1, 2]', 'abc', 'zz')",
        "CREATE TABLE ta (id int, ts timestamp)",
        "CREATE TABLE tb (id int, ts timestamptz, d timestamp)",
        "INSERT INTO ta VALUES (1, '2020-01-01 00:00')",
        "INSERT INTO tb VALUES (1, '2020-01-01 00:00+00', '2020-01-01 09:00')",
        "SET timezone = 'Asia/Tokyo'",
    ] {
        ok(&mut s, sql);
    }
    for (item, cond, want) in [
        ("sum(y.n)", "true", "70"),
        ("sum(y.n) OVER ()", "true", "70"),
        ("jsonb_array_length(y.j)", "true", "2"),
        ("1", "y.b", "1"),
        ("1", "x.n = 'abc' OR y.s = 'abc'", "1"),
        ("1", "y.o = 1.0", "1"),
        ("1", "y.d = 'zz'", "1"),
        (
            "(SELECT max(i.s) FROM jb i WHERE i.s = 'abc' AND x.s = 5)",
            "true",
            "abc",
        ),
    ] {
        let sql = format!("SELECT {item} FROM ja x JOIN jb y ON x.id = y.id WHERE {cond}");
        assert_eq!(ok(&mut s, &sql), [want], "{sql}");
    }
    let wide = "1|1|7|1|x|5|2020-01-01|1|t|70|1|[1, 2]|abc|zz";
    for cond in ["y.b", "y.n = 70", "y.n - 1 = 69 AND x.n = '7'"] {
        let sql = format!("SELECT * FROM ja x JOIN jb y ON x.id = y.id WHERE {cond}");
        assert_eq!(ok(&mut s, &sql), [wide], "{sql}");
    }
    for sql in [
        "SELECT sum(d.n) FROM ja x JOIN (SELECT 70 n) d ON true",
        "WITH c AS (SELECT n, b FROM jb) SELECT sum(c.n) FROM ja x JOIN c ON true WHERE c.b",
        "SELECT sum(d.n) FROM ja x, LATERAL (SELECT y.n FROM jb y WHERE y.id = x.id) d",
    ] {
        assert_eq!(ok(&mut s, sql), ["70"], "{sql}");
    }
    for (sql, want) in [
        // no other name is qualified
        (
            "SELECT count(*) FROM ja x, jb y, jsonb_array_elements(y.j)",
            "2",
        ),
        (
            "SELECT sum((ARRAY[y.n])[1]) FROM ja x CROSS JOIN jb y",
            "70",
        ),
        (
            "SELECT b.ts::date, a.ts::date FROM ta a, tb b",
            "2020-01-01|2020-01-01",
        ),
        (
            "SELECT b.ts::timestamp, a.ts::timestamptz FROM ta a, tb b",
            "2020-01-01 09:00:00|2020-01-01 00:00:00+09",
        ),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
    assert_eq!(
        ok(
            &mut s,
            "SELECT b.ts = b.d, b.ts = a.ts, a.ts = b.d FROM ta a JOIN tb b ON a.id = b.id"
        ),
        ["t|f|f"]
    );
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn a_star_lists_the_tables_as_written() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE sa (id int, p int)",
        "CREATE TABLE sb (id int, q int)",
        "CREATE TABLE big (id int, p int)",
        "CREATE TABLE nocol ()",
        "INSERT INTO sa VALUES (1, 10), (2, 20)",
        "INSERT INTO sb VALUES (1, 30), (2, 40)",
        "INSERT INTO big SELECT g, g FROM generate_series(1, 2000) g",
        "INSERT INTO nocol DEFAULT VALUES",
        "CREATE TABLE ins (a int, b int, c int, d int)",
        "INSERT INTO ins SELECT * FROM sa JOIN sb ON sa.id = sb.id WHERE q = 30",
        "CREATE VIEW v AS SELECT * FROM sa x (i, j) JOIN sb y (k, l) ON i = k WHERE l = 30",
    ] {
        ok(&mut s, sql);
    }
    let join = "FROM sa x JOIN sb y ON x.id = y.id WHERE y.q = 30";
    for (sql, want) in [
        ("SELECT * FROM ins".to_string(), "1|10|1|30"),
        ("SELECT * FROM v".to_string(), "1|10|1|30"),
        (format!("SELECT * {join}"), "1|10|1|30"),
        (format!("SELECT 7, *, x.p + 1 {join}"), "7|1|10|1|30|11"),
        (
            format!("SELECT *, row_number() OVER () {join}"),
            "1|10|1|30|1",
        ),
        (format!("SELECT * {join} ORDER BY 4 LIMIT 1"), "1|10|1|30"),
        (
            "SELECT * FROM nocol x JOIN sa y ON true WHERE y.p = 10".to_string(),
            "1|10",
        ),
        (
            "SELECT * FROM (SELECT) x JOIN sa y ON true WHERE y.p = 10".to_string(),
            "1|10",
        ),
    ] {
        assert_eq!(ok(&mut s, &sql), [want], "{sql}");
    }
    // with statistics the smallest table is joined first
    ok(&mut s, "ANALYZE");
    let three = "SELECT * FROM big x JOIN big z ON x.p = z.p JOIN sb y ON y.id = z.id ORDER BY 1";
    assert_eq!(ok(&mut s, three), ["1|1|1|1|1|30", "2|2|2|2|2|40"]);
    assert_eq!(one(&mut s, "SELECT count(*) FROM big"), "2000");
    let _ = child.kill();
    let _ = child.wait();
}
