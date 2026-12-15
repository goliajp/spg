use super::*;

const Y9: &str = "0x111213141516171819";
const A: Diagnostic<'static> = (
    "Warning",
    "1292",
    "Truncated incorrect BINARY value: 'x'010203040506070809''",
);
const B: Diagnostic<'static> = (
    "Warning",
    "1292",
    "Truncated incorrect BINARY value: 'x'111213141516171819''",
);
const UNKNOWN: Diagnostic<'static> = ("Error", "1054", "Unknown column 'nocol' in 'where clause'");
const IN_UNKNOWN: Diagnostic<'static> = (
    "Error",
    "1054",
    "Unknown column 'nocol' in 'IN/ALL/ANY subquery'",
);
const AMBIGUOUS: Diagnostic<'static> = ("Error", "1052", "Column 'i' in where clause is ambiguous");

fn exact_diagnostics(s: &mut TcpStream, expected: &[Diagnostic<'_>]) {
    let actual = query_rows(s, "SHOW WARNINGS");
    assert_eq!(actual.len(), expected.len(), "{actual:?}");
    for (actual, (level, code, message)) in actual.iter().zip(expected) {
        assert_eq!(
            [
                actual[0].as_deref(),
                actual[1].as_deref(),
                actual[2].as_deref()
            ],
            [Some(*level), Some(*code), Some(*message)]
        );
    }
}

fn check(s: &mut TcpStream, sql: &str, want: ResultSet, diagnostics: &[Diagnostic<'_>]) {
    let sql = sql.replace("X9", X9).replace("Y9", Y9);
    send_query(s, &sql);
    assert_eq!(result(s, false), want, "{sql}");
    exact_diagnostics(s, diagnostics);
    match &want {
        ResultSet::Error(code) => {
            assert_eq!(prepare(s, &sql), Err(*code), "{sql}");
            exact_diagnostics(s, diagnostics);
        }
        _ => {
            let (id, _, _, count) = prepare(s, &sql).unwrap();
            assert_eq!(usize::from(count), diagnostics.len(), "{sql}");
            exact_diagnostics(s, diagnostics);
            for _ in 0..2 {
                assert_eq!(execute(s, id, None), want, "{sql}");
                exact_diagnostics(s, &[]);
            }
        }
    }
}

#[test]
fn diagnostics_interleave_references_with_direct_subqueries() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "hex_conditions");
    for sql in [
        "SET sql_mode = ''",
        "CREATE TABLE t (i int)",
        "INSERT INTO t VALUES (1), (2)",
    ] {
        exec_ok(&mut s, sql);
    }
    for (predicate, expected, diagnostics) in [
        (
            "(SELECT 1 WHERE NOT X9) + (SELECT 2 WHERE NOT Y9) = 3 ORDER BY i",
            ResultSet::Rows("1|2".into()),
            &[A, B][..],
        ),
        (
            "(SELECT 2 WHERE NOT Y9) + (SELECT 1 WHERE NOT X9) = 3 ORDER BY i",
            ResultSet::Rows("1|2".into()),
            &[B, A],
        ),
        (
            "(SELECT 1 WHERE NOT X9) + nocol > 1",
            ResultSet::Error(1054),
            &[A, UNKNOWN],
        ),
        (
            "nocol + (SELECT 1 WHERE NOT X9) > 1",
            ResultSet::Error(1054),
            &[UNKNOWN],
        ),
        (
            "(SELECT 1 WHERE NOT X9) IN (SELECT 1 WHERE NOT Y9) ORDER BY i",
            ResultSet::Rows("1|2".into()),
            &[B, A],
        ),
        (
            "nocol IN (SELECT 1 WHERE NOT Y9)",
            ResultSet::Error(1054),
            &[B, IN_UNKNOWN],
        ),
    ] {
        check(
            &mut s,
            &format!("SELECT i FROM t WHERE {predicate}"),
            expected,
            diagnostics,
        );
    }
}

#[test]
fn marked_conditions_report_clause_specific_errors_before_later_reads() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "hex_conditions");
    setup(&mut s);
    exec_ok(&mut s, "SET sql_mode = 'STRICT_ALL_TABLES'");
    for (sql, errno, diagnostics) in [
        (
            "UPDATE t SET i = i + 1 WHERE nocol LIKE 'a%' AND NOT X9",
            1054,
            &[UNKNOWN][..],
        ),
        (
            "SELECT i FROM t WHERE (CASE WHEN nocol > 1 THEN 1 ELSE 0 END) AND NOT X9",
            1054,
            &[UNKNOWN],
        ),
        (
            "SELECT i FROM t WHERE nocol IN (SELECT i FROM u) AND NOT X9",
            1054,
            &[IN_UNKNOWN],
        ),
        (
            "SELECT t.i FROM t JOIN u ON t.i = u.i WHERE i > 1 AND NOT X9",
            1052,
            &[AMBIGUOUS],
        ),
        (
            "SELECT t.i FROM t JOIN u ON t.i = u.i WHERE NOT X9 AND i > 1",
            1052,
            &[A, AMBIGUOUS],
        ),
    ] {
        check(&mut s, sql, ResultSet::Error(errno), diagnostics);
    }
    assert_eq!(
        shown(&query_rows(&mut s, "SELECT i FROM t ORDER BY i")),
        "1|2|3"
    );
    exact_diagnostics(&mut s, &[]);

    exec_ok(&mut s, "CREATE TABLE v (j int)");
    exec_ok(&mut s, "INSERT INTO v VALUES (1), (2)");
    for sql in [
        "SELECT t.i FROM t JOIN u ON t.i = u.i WHERE t.i > 1 AND NOT X9 ORDER BY t.i",
        "SELECT i FROM t JOIN v ON t.i = v.j WHERE i > 1 AND NOT X9 ORDER BY i",
        "SELECT i FROM t JOIN u USING (i) WHERE i > 1 AND NOT X9 ORDER BY i",
    ] {
        check(&mut s, sql, ResultSet::Rows("2".into()), &[A]);
    }
}

#[test]
fn joined_conditions_only_see_the_input_columns_of_their_join() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "hex_conditions");
    for sql in [
        "SET sql_mode = ''",
        "CREATE TABLE t (i int)",
        "CREATE TABLE s (j int)",
        "CREATE TABLE u (i int)",
        "CREATE TABLE v (i int)",
        "INSERT INTO t VALUES (1), (2)",
        "INSERT INTO s VALUES (1), (2)",
        "INSERT INTO u VALUES (1), (2)",
        "INSERT INTO v VALUES (1), (2)",
    ] {
        exec_ok(&mut s, sql);
    }
    for sql in [
        "SELECT t.i FROM t LEFT JOIN s ON i=s.j AND NOT X9 LEFT JOIN u ON t.i=u.i ORDER BY t.i",
        "SELECT t.i FROM t JOIN u USING (i) JOIN s ON s.j=t.i WHERE i > 0 AND NOT X9 ORDER BY t.i",
    ] {
        check(&mut s, sql, ResultSet::Rows("1|2".into()), &[A]);
    }
    for (sql, diagnostic) in [
        (
            "SELECT t.i FROM t LEFT JOIN s ON t.i=s.j LEFT JOIN u ON i=s.j AND NOT X9 ORDER BY t.i",
            ("Error", "1052", "Column 'i' in on clause is ambiguous"),
        ),
        (
            "SELECT t.i FROM t JOIN u USING (i) JOIN v ON v.i=t.i WHERE i > 0 AND NOT X9 ORDER BY t.i",
            AMBIGUOUS,
        ),
        (
            "SELECT t.i FROM t NATURAL JOIN u JOIN v ON v.i=t.i WHERE i > 0 AND NOT X9 ORDER BY t.i",
            AMBIGUOUS,
        ),
    ] {
        check(&mut s, sql, ResultSet::Error(1052), &[diagnostic]);
    }
}

#[test]
fn optimizer_preserves_diagnostics_of_join_and_derived_conditions() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "hex_conditions");
    for sql in [
        "SET sql_mode = ''",
        "CREATE TABLE t (i INT)",
        "CREATE TABLE s (i INT)",
        "CREATE TABLE u (i INT)",
        "INSERT INTO t VALUES (1),(2),(3),(4),(5),(6),(7),(8),(9),(10),(11),(12),(13),(14),(15),(16)",
        "INSERT INTO s VALUES (1),(2),(3),(4)",
        "INSERT INTO u VALUES (2),(3)",
    ] {
        exec_ok(&mut s, sql);
    }
    let _ = query_rows(&mut s, "ANALYZE TABLE t,s,u");
    for after_refresh in [false, true] {
        if after_refresh {
            let _ = query_rows(&mut s, "ANALYZE TABLE t");
        }
        for (sql, rows, diagnostics) in [
            (
                "SELECT t.i FROM t JOIN s ON t.i=s.i AND NOT X9 JOIN u ON s.i=u.i ORDER BY t.i",
                "2|3",
                &[A][..],
            ),
            (
                "SELECT t.i FROM t JOIN s ON t.i=s.i AND X9 JOIN u ON s.i=u.i ORDER BY t.i",
                "",
                &[A][..],
            ),
            (
                "SELECT t.i FROM t JOIN s ON t.i=s.i AND NOT 0x00 JOIN u ON s.i=u.i ORDER BY t.i",
                "2|3",
                &[][..],
            ),
            (
                "SELECT i FROM (SELECT i FROM t WHERE 1=0) d WHERE NOT X9 ORDER BY i",
                "",
                &[A][..],
            ),
            (
                "SELECT i FROM (SELECT i FROM t WHERE NOT X9) d WHERE 1=0 ORDER BY i",
                "",
                &[A][..],
            ),
            (
                "SELECT i FROM (SELECT i FROM t WHERE 1=0) d WHERE NOT 0x00 ORDER BY i",
                "",
                &[][..],
            ),
        ] {
            check(&mut s, sql, ResultSet::Rows(rows.into()), diagnostics);
            if !after_refresh {
                check(&mut s, sql, ResultSet::Rows(rows.into()), diagnostics);
            }
        }
    }
}
