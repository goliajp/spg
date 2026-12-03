//! 9.2.0 — a FROM item's whole row given where it does not fit. A
//! multi-argument built-in was not judged (`string_agg(b, ',')` failed at
//! run time with SPG's own words); a subquery's call over an outer row
//! named it `unknown`; a grouped query reading a whole row outside an
//! aggregate said `column "b" does not exist`. Each is PostgreSQL 18.6's
//! refusal now, at the place PostgreSQL points to.

use crate::e2e_error_position_900::{at, open, refused, run};

#[test]
fn a_whole_row_where_it_does_not_fit_is_refused_as_postgresql_refuses_it() {
    let dir = crate::common::tmp_base().join(format!("spg-e2e-wrc-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = crate::common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = crate::common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(&mut s, "CREATE TABLE fa (x int, y text)");
    run(&mut s, "INSERT INTO fa VALUES (1, 'p')");
    for (sql, code, msg, needle) in [
        (
            "SELECT string_agg(b, ',') FROM fa b",
            "42883",
            "function string_agg(fa, unknown) does not exist",
            "string_agg",
        ),
        (
            "SELECT (SELECT nosuch(b)) FROM fa b",
            "42883",
            "function nosuch(fa) does not exist",
            "nosuch",
        ),
        (
            "SELECT * FROM fa b, LATERAL (SELECT nosuch(b)) s",
            "42883",
            "function nosuch(fa) does not exist",
            "nosuch",
        ),
        (
            "SELECT count(b), to_json(b) FROM fa b",
            "42803",
            "column \"b.*\" must appear in the GROUP BY clause or be used in an aggregate function",
            "b) FROM",
        ),
    ] {
        let (c, m, p) = refused(&mut s, sql);
        assert_eq!((c.as_str(), m.as_str()), (code, msg), "{sql}");
        assert_eq!(p, Some(at(sql, needle)), "{sql}");
    }
    // a built-in taking a row there takes it
    for sql in [
        "SELECT concat(b, 'x'), format('%s-%s', b, 1), json_build_object('k', b) FROM fa b",
        "SELECT count(*) FROM fa b GROUP BY b",
    ] {
        run(&mut s, sql);
    }
    std::fs::remove_dir_all(&dir).ok();
}

/// `nq (a, b)`, `nr (a, c)` and `tb (x)`, one row each, and a connection.
pub(crate) fn namesakes() -> (
    crate::common::ChildGuard,
    std::net::TcpStream,
    std::path::PathBuf,
) {
    use crate::e2e_table_locks_920::{spawn, unique_dir};
    let dir = unique_dir();
    let (raw, addr) = spawn(&dir);
    let child = crate::common::ChildGuard(raw);
    let mut s = open(&addr);
    for sql in [
        "CREATE TABLE nq (a int, b text)",
        "INSERT INTO nq VALUES (1, 'x')",
        "CREATE TABLE nr (a int, c text)",
        "INSERT INTO nr VALUES (2, 'y')",
        "CREATE TABLE tb (x int)",
        "INSERT INTO tb VALUES (3)",
        "CREATE SCHEMA sa",
        "CREATE VIEW sa.b AS SELECT a, b FROM nq",
    ] {
        run(&mut s, sql);
    }
    (child, s, dir)
}

pub(crate) fn answers(s: &mut std::net::TcpStream, cases: &[(&str, &str)]) {
    for (sql, want) in cases {
        let got = crate::e2e_table_locks_920::ok(s, sql);
        assert_eq!(got, vec![(*want).to_string()], "{sql}");
    }
}

/// A column of any level, inner or outer, takes a bare name before a whole
/// row of any level does; every answer measured on PostgreSQL 18.6.
#[test]
fn a_column_named_like_an_alias_is_the_column_at_every_level() {
    let (_child, mut s, dir) = namesakes();
    answers(
        &mut s,
        &[
            // the alias and the column are of one item
            ("SELECT (SELECT upper(b)) FROM nq b", "X"),
            ("SELECT (SELECT pg_typeof(b)) FROM nq b", "text"),
            (
                "SELECT x.u FROM nq b, LATERAL (SELECT upper(b) AS u) x",
                "X",
            ),
            // a view's own column, the view of another schema
            ("SELECT b FROM sa.b", "x"),
            ("SELECT (SELECT upper(b)) FROM sa.b", "X"),
            // an outer column, an inner alias
            ("SELECT (SELECT upper(b) FROM nr b) FROM nq", "X"),
            ("SELECT (SELECT pg_typeof(b) FROM nr b) FROM nq", "text"),
            ("SELECT (SELECT string_agg(b, ',') FROM nr b) FROM nq", "x"),
            (
                "SELECT a FROM nq WHERE (SELECT b::text FROM nr b) = 'x'",
                "1",
            ),
            (
                "SELECT a FROM nq WHERE EXISTS (SELECT 1 FROM nr b WHERE upper(b) = 'X')",
                "1",
            ),
            (
                "SELECT a FROM nq WHERE 'X' IN (SELECT upper(b) FROM nr b)",
                "1",
            ),
            (
                "SELECT (SELECT upper(b) FROM nr b LIMIT 1) FROM nq GROUP BY b",
                "X",
            ),
            (
                "SELECT s.t FROM nq, LATERAL (SELECT upper(b) AS t FROM nr b) s",
                "X",
            ),
            (
                "SELECT (SELECT upper(b) FROM nr b) FROM nq JOIN nq y USING (b)",
                "X",
            ),
            // the outer item has the inner alias too
            ("SELECT (SELECT upper(b) FROM nr b) FROM nq b", "X"),
            (
                "SELECT a FROM nq b WHERE EXISTS (SELECT 1 FROM nr b WHERE b = 'x' AND b.a = 2)",
                "1",
            ),
            // an inner column, an outer alias
            ("SELECT (SELECT pg_typeof(b) FROM nq) FROM nr b", "text"),
            (
                "SELECT (SELECT upper(b) FROM (SELECT 'z'::text AS b) q) FROM nr b",
                "Z",
            ),
            (
                "SELECT (SELECT upper(b) FROM unnest(ARRAY['z']) b) FROM nr b",
                "Z",
            ),
            (
                "WITH w AS (SELECT 'z'::text AS b) SELECT (SELECT upper(b) FROM w) FROM nr b",
                "Z",
            ),
            // both at one level
            ("SELECT pg_typeof(b) FROM nr b, nq", "text"),
            ("SELECT upper(b) FROM nr b, (SELECT 'z'::text AS b) q", "Z"),
            (
                "WITH RECURSIVE x(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM x WHERE x < 3) \
                 SELECT sum(x) FROM x",
                "6",
            ),
            // three levels
            ("SELECT (SELECT (SELECT upper(b)) FROM nr b) FROM nq", "X"),
            (
                "SELECT (SELECT (SELECT upper(b) FROM nr b) FROM nr b) FROM nq b",
                "X",
            ),
            // no column has the name: the row, however deep
            (
                "SELECT (SELECT (SELECT pg_typeof(b)) FROM nr) FROM nr b",
                "nr",
            ),
            (
                "SELECT (SELECT row_to_json(r)) FROM nr r",
                r#"{"a":2,"c":"y"}"#,
            ),
            // a derived table does not see its neighbour's column
            ("SELECT s.b FROM nq, (SELECT b FROM nr b) s", "(2,y)"),
            (
                "SELECT s.n FROM nq, (SELECT count(b) AS n FROM nr b) s",
                "1",
            ),
            // a write
            (
                "UPDATE nr SET a = 7 WHERE EXISTS (SELECT 1 FROM tb c WHERE c = 'y') RETURNING a",
                "7",
            ),
        ],
    );
    let sql = "SELECT (SELECT (SELECT upper(b)) FROM nr) FROM nr b";
    let (c, m, _) = refused(&mut s, sql);
    let want = ("42883", "function upper(nr) does not exist");
    assert_eq!((c.as_str(), m.as_str()), want, "{sql}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_function_of_rows_takes_no_column_named_like_the_row() {
    let (_child, mut s, dir) = namesakes();
    run(&mut s, "CREATE TABLE e0 (x int)");
    for (sql, types) in [
        ("SELECT row_to_json(x) FROM tb x", "integer"),
        ("SELECT row_to_json(x, true) FROM tb x", "integer, boolean"),
        ("SELECT (SELECT row_to_json(x)) FROM tb x", "integer"),
        ("SELECT row_to_json(x) FROM e0 x", "integer"),
        ("SELECT row_to_json(b) FROM nr b, nq", "text"),
        ("SELECT (SELECT row_to_json(b) FROM nr b) FROM nq", "text"),
        ("SELECT (SELECT row_to_json(b) FROM nq) FROM nr b", "text"),
        ("SELECT row_to_json(5)", "integer"),
    ] {
        let (c, m, p) = refused(&mut s, sql);
        let want = format!("function row_to_json({types}) does not exist");
        assert_eq!((c.as_str(), m), ("42883", want), "{sql}");
        assert_eq!(p, Some(at(sql, "row_to_json")), "{sql}");
    }
    // a row, whatever column is named like it
    run(&mut s, "CREATE TYPE comp AS (p int, q text)");
    run(&mut s, "CREATE TABLE tc (x comp)");
    run(&mut s, "INSERT INTO tc VALUES (ROW(1, 'z'))");
    answers(
        &mut s,
        &[
            ("SELECT row_to_json(x) FROM tc x", r#"{"p":1,"q":"z"}"#),
            (
                "SELECT (SELECT row_to_json(x) FROM tc) FROM tb x",
                r#"{"p":1,"q":"z"}"#,
            ),
            ("SELECT row_to_json(x.*) FROM tb x", r#"{"x":3}"#),
            ("SELECT row_to_json(tb) FROM tb", r#"{"x":3}"#),
            (
                "WITH w AS MATERIALIZED (SELECT ROW(1, 2) AS r) SELECT row_to_json(r) FROM w",
                r#"{"f1":1,"f2":2}"#,
            ),
            ("SELECT row_to_json(NULL) IS NULL", "t"),
        ],
    );
    std::fs::remove_dir_all(&dir).ok();
}

pub(crate) fn refuse(s: &mut std::net::TcpStream, sql: &str, want: (&str, &str)) {
    let (c, m, _) = refused(s, sql);
    assert_eq!((c.as_str(), m.as_str()), want, "{sql}");
}

#[test]
fn a_with_query_hides_the_relation_it_is_named_like() {
    let (_child, mut s, dir) = namesakes();
    answers(
        &mut s,
        &[
            (
                "WITH nr AS (SELECT 'k'::text AS b) SELECT (SELECT upper(b) FROM nr) FROM nq b",
                "K",
            ),
            (
                "WITH nq AS (SELECT 'z' AS z) SELECT (SELECT b::text FROM nr b) FROM nq",
                "(2,y)",
            ),
            (
                "WITH nr AS MATERIALIZED (SELECT 'k'::text AS b) \
                 SELECT (SELECT upper(b) FROM (SELECT * FROM nr) d) FROM nq b",
                "K",
            ),
            // a body reads the relation, and the WITH queries before it
            (
                "WITH nr AS (SELECT a, c FROM nr) SELECT (SELECT upper(b) FROM nr b) FROM nq",
                "X",
            ),
            (
                "WITH nr AS (SELECT c AS b FROM nr) SELECT (SELECT upper(b) FROM nr) FROM nq b",
                "Y",
            ),
            (
                "WITH nr AS (SELECT 'k'::text AS b), w AS (SELECT * FROM nr) \
                 SELECT (SELECT upper(b) FROM w) FROM nq b",
                "K",
            ),
            (
                "WITH w AS (SELECT * FROM nr), nr AS (SELECT 'k'::text AS b) \
                 SELECT (SELECT upper(b) FROM w) FROM nq b",
                "X",
            ),
            // a name with its schema is the relation
            (
                "WITH nr AS (SELECT 'k'::text AS b) \
                 SELECT (SELECT upper(b) FROM public.nr) FROM nq b",
                "X",
            ),
            (
                "WITH RECURSIVE nr AS (SELECT 1 AS b UNION ALL SELECT b + 1 FROM nr WHERE b < 3) \
                 SELECT (SELECT sum(b) FROM nr) FROM nq b",
                "6",
            ),
        ],
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// ORDER BY and DISTINCT ON read an output column first, GROUP BY once the
/// query has no such column.
#[test]
fn an_output_column_named_like_an_outer_one_is_the_output_column() {
    let (_child, mut s, dir) = namesakes();
    run(&mut s, "INSERT INTO nr VALUES (4, 'w')");
    answers(
        &mut s,
        &[
            (
                "SELECT ARRAY(SELECT a AS b FROM nr b GROUP BY b ORDER BY 1) FROM nq",
                "{2,4}",
            ),
            (
                "SELECT ARRAY(SELECT DISTINCT ON (b) a AS b FROM nr b) FROM nq",
                "{2,4}",
            ),
            (
                "SELECT ARRAY(SELECT a AS b FROM nr b ORDER BY b DESC) FROM nq",
                "{4,2}",
            ),
            // in an expression, or no output column: the outer one
            (
                "SELECT ARRAY(SELECT DISTINCT ON (upper(b)) 5 AS b FROM nr b) FROM nq",
                "{5}",
            ),
            (
                "SELECT ARRAY(SELECT count(*) FROM nr b GROUP BY b) FROM nq",
                "{2}",
            ),
        ],
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// An item that hides the outer one a name reads is renamed for the
/// statement, with every reference to it and none of its columns' names.
#[test]
fn an_item_hiding_the_one_a_name_reads_keeps_its_references() {
    let (_child, mut s, dir) = namesakes();
    for sql in [
        "CREATE TABLE sa.n (a int, c text)",
        "INSERT INTO sa.n VALUES (77, 'in')",
        "CREATE TABLE tn (a int, n text)",
        "INSERT INTO tn VALUES (1, 'x')",
        "CREATE TABLE tx (a int, x text)",
        "INSERT INTO tx VALUES (5, 'e')",
    ] {
        run(&mut s, sql);
    }
    answers(
        &mut s,
        &[
            (
                "SELECT q.b || q.u FROM nq b, LATERAL (SELECT b.*::text, upper(b) u FROM nr b) q",
                "(2,y)X",
            ),
            (
                "SELECT row_to_json(q) FROM nq b, LATERAL (SELECT b.*::text, upper(b) u FROM nr b) q",
                r#"{"b":"(2,y)","u":"X"}"#,
            ),
            // an item of another schema, held under its key
            (
                "SELECT (SELECT upper(n) || n.a || n.c FROM sa.n) FROM tn n",
                "X77in",
            ),
            (
                "SELECT (SELECT upper(n) || sa.n.c FROM sa.n WHERE n.a = 77) FROM tn n",
                "Xin",
            ),
            (
                "SELECT (SELECT upper(n) || (SELECT nr.c || n.c FROM nr) FROM sa.n) FROM tn n",
                "Xyin",
            ),
            // the renamed item's row, named bare
            (
                "SELECT (SELECT upper(x) || b::text FROM nr b, nr x) FROM tx b",
                "E(2,y)",
            ),
            (
                "SELECT (SELECT upper(x) || (SELECT row_to_json(b)::text) FROM nr b, nr x) FROM tx b",
                r#"E{"a":2,"c":"y"}"#,
            ),
            // the new name is taken by no item inside
            (
                "SELECT (SELECT count(*) FROM nr b \
                 WHERE b = 'x' AND EXISTS (SELECT 1 FROM nr b_1 WHERE b.a = b_1.a - 1)) FROM nq b",
                "0",
            ),
        ],
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_subquery_of_a_written_row_reads_columns_first() {
    let (_child, mut s, dir) = namesakes();
    run(&mut s, "CREATE TABLE ins (k int PRIMARY KEY, v text)");
    let inner = "(SELECT upper(b) FROM nr b)";
    let value = format!("(SELECT {inner} FROM nq)");
    let values = format!("INSERT INTO ins VALUES (1, {value}) RETURNING v");
    let conflict = format!(
        "INSERT INTO ins VALUES (1, 'q') ON CONFLICT (k) DO UPDATE SET v = {value} || 'c' RETURNING v"
    );
    let matched = format!(
        "MERGE INTO ins t USING nq s ON t.k = 1 \
         WHEN MATCHED AND {inner} = 'X' THEN UPDATE SET v = {inner} || 'm' RETURNING t.v"
    );
    let inserted = format!(
        "MERGE INTO ins t USING nq s ON {inner} = 'none' \
         WHEN NOT MATCHED THEN INSERT VALUES (3, {inner} || 'i') RETURNING v || {inner}"
    );
    let source = format!(
        "MERGE INTO ins t USING (SELECT {inner} AS u FROM nq) s ON false \
         WHEN NOT MATCHED THEN INSERT VALUES (4, s.u || 'j') RETURNING t.v"
    );
    let in_with = format!(
        "WITH w AS (MERGE INTO ins t USING nq s ON false \
         WHEN NOT MATCHED THEN INSERT VALUES (5, {inner} || 'k') RETURNING t.v) TABLE w"
    );
    answers(
        &mut s,
        &[
            (values.as_str(), "X"),
            (&conflict, "Xc"),
            (&matched, "Xm"),
            (&inserted, "XiX"),
            (&source, "Xj"),
            (&in_with, "Xk"),
            // an INSERT reads the source alone, though the target has the column
            (
                "MERGE INTO nq USING nq s ON false WHEN NOT MATCHED \
                 THEN INSERT VALUES (9, (SELECT upper(b) || 'l' FROM nr b)) RETURNING nq.b",
                "Xl",
            ),
        ],
    );
    let ambiguous = ("42702", "column reference \"b\" is ambiguous");
    for sql in [
        "UPDATE nq SET a = 1 FROM (SELECT 'X' b) b WHERE upper(b) = 'X'",
        "MERGE INTO nq USING nq s ON true WHEN MATCHED \
         THEN UPDATE SET b = (SELECT upper(b) FROM nr b)",
    ] {
        refuse(&mut s, sql, ambiguous);
    }
    std::fs::remove_dir_all(&dir).ok();
}

/// A JOIN's ON reads the items joined so far, back to the last comma.
#[test]
fn an_on_does_not_read_an_item_joined_after_it() {
    let (_child, mut s, dir) = namesakes();
    answers(
        &mut s,
        &[
            (
                "SELECT (SELECT count(*) FROM nr x JOIN nr y ON upper(b) = 'X' \
                 JOIN (SELECT 'zz' AS b) z ON true) FROM nq b",
                "1",
            ),
            (
                "SELECT (SELECT count(*) FROM nr x JOIN nr y ON upper(b) = 'X' \
                 JOIN (SELECT 'zz' AS b) z ON true) FROM nq",
                "1",
            ),
            (
                "SELECT (SELECT count(*) FROM (SELECT 'zz' AS b) z, \
                 nr y JOIN nr x ON upper(b) = 'X') FROM nq",
                "1",
            ),
        ],
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_starred_row_is_the_row_whatever_column_is_named_like_it() {
    let (_child, mut s, dir) = namesakes();
    for (sql, args) in [
        ("SELECT nosuch(b.*) FROM nq b WHERE false", "nq"),
        ("SELECT nosuch(b.*, b) FROM nq b WHERE false", "nq, text"),
        ("SELECT nosuch(b.*) FROM nr b, nq WHERE false", "nr"),
        (
            "SELECT (SELECT nosuch(b.*) FROM nr) FROM nq b WHERE false",
            "nq",
        ),
        ("SELECT nosuch(b) FROM nq b WHERE false", "text"),
    ] {
        let want = format!("function nosuch({args}) does not exist");
        refuse(&mut s, sql, ("42883", &want));
    }
    std::fs::remove_dir_all(&dir).ok();
}
