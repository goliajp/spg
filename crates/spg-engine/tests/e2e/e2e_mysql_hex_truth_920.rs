//! 9.2.0 — a hexadecimal or bit literal where MySQL takes a truth value is
//! the unsigned number its bytes make (MySQL 9.7.4): `x'00'` is false and
//! `x'41'` true. One of more than eight bytes past its leading zeros is 0
//! with warning 1292, given once a statement where it is written as the
//! operand of IS, NOT, AND, OR or XOR, and each time it is read as the
//! condition of IF or CASE WHEN. SPG read every such literal as true.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

const X9: &str = "0x010203040506070809";
const X9W: &str = "Truncated incorrect BINARY value: 'x'010203040506070809''";

fn my() -> Engine {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    e.execute("SET sql_mode = ''").unwrap();
    e.execute("CREATE TABLE t (i int, vb varbinary(16))")
        .unwrap();
    e.execute("INSERT INTO t VALUES (1, '123456789'), (2, 'abc'), (3, x'00')")
        .unwrap();
    e
}

fn cell(v: &Value<'_>) -> String {
    match v {
        Value::Null => "NULL".into(),
        Value::Bool(b) => u8::from(*b).to_string(),
        other => spg_engine::eval::value_to_text(other),
    }
}

/// The rows `sql` answers, `,` between values and `|` between rows.
fn rows(e: &mut Engine, sql: &str) -> String {
    let sql = sql.replace("X9", X9);
    match e.execute(&sql).unwrap_or_else(|err| panic!("{sql}: {err}")) {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| r.values.iter().map(cell).collect::<Vec<_>>().join(","))
            .collect::<Vec<_>>()
            .join("|"),
        other => panic!("{sql}: expected rows, got {other:?}"),
    }
}

fn warnings(e: &Engine) -> Vec<String> {
    e.mysql_warnings()
        .iter()
        .map(|w| format!("{} {}", w.code, w.message))
        .collect()
}

/// `n` warnings of the literal `X9`.
fn x9(n: usize) -> Vec<String> {
    vec![format!("1292 {X9W}"); n]
}

/// Each `(sql, rows, warnings)`, in a fresh table.
fn check(cases: &[(&str, &str, Vec<String>)]) {
    for (sql, want, warned) in cases {
        let mut e = my();
        assert_eq!(rows(&mut e, sql), *want, "{sql}");
        assert_eq!(warnings(&e), *warned, "{sql}");
    }
}

#[test]
fn a_literal_is_the_number_its_bytes_are() {
    let mut cases = Vec::new();
    for (literal, truth) in [
        ("x'41'", 1),
        ("x'00'", 0),
        ("0x31", 1),
        ("0x0102030405060708", 1),
        ("b'1'", 1),
        ("x'000000000000000001'", 1),
        ("b'0'", 0),
    ] {
        let sql = format!("SELECT i, {literal} IS TRUE FROM t ORDER BY i");
        let want = format!("1,{truth}|2,{truth}|3,{truth}");
        cases.push((sql, want, vec![]));
    }
    for (expr, want, warned) in [
        ("NOT x'00'", "1,1|2,1|3,1", vec![]),
        ("IF(b'0', 1, 0)", "1,0|2,0|3,0", vec![]),
        ("CASE WHEN x'00' THEN 1 ELSE 0 END", "1,0|2,0|3,0", vec![]),
        ("1 XOR X9", "1,1|2,1|3,1", x9(1)),
    ] {
        let sql = format!("SELECT i, {expr} FROM t ORDER BY i");
        cases.push((sql, want.to_string(), warned));
    }
    let cases: Vec<(&str, &str, Vec<String>)> = cases
        .iter()
        .map(|(s, w, x)| (s.as_str(), w.as_str(), x.clone()))
        .collect();
    check(&cases);
}

#[test]
fn a_literal_past_eight_bytes_is_zero_and_warns_once_where_it_is() {
    check(&[
        (
            "SELECT i, X9 IS TRUE FROM t ORDER BY i",
            "1,0|2,0|3,0",
            x9(1),
        ),
        ("SELECT X9 IS TRUE, X9 IS TRUE FROM t", "0,0|0,0|0,0", x9(2)),
        (
            "SELECT X9 IS TRUE, 0x0102030405060708090a IS TRUE FROM t",
            "0,0|0,0|0,0",
            vec![
                format!("1292 {X9W}"),
                "1292 Truncated incorrect BINARY value: 'x'0102030405060708090a''".into(),
            ],
        ),
        (
            "SELECT x'313233343536373839' IS TRUE FROM t",
            "0|0|0",
            vec!["1292 Truncated incorrect BINARY value: 'x'313233343536373839''".into()],
        ),
        ("SELECT X9 IS TRUE FROM t WHERE i > 100", "", vec![]),
    ]);
}

#[test]
fn if_and_case_warn_each_row() {
    check(&[
        ("SELECT IF(X9, 1, 0) FROM t", "0|0|0", x9(3)),
        (
            "SELECT CASE WHEN X9 THEN 1 ELSE 0 END FROM t",
            "0|0|0",
            x9(3),
        ),
        ("SELECT IF(X9 IS TRUE, 1, 0) FROM t", "0|0|0", x9(1)),
        ("SELECT IF(NOT X9, 1, 0) FROM t", "1|1|1", x9(1)),
    ]);
}

#[test]
fn aggregates_count_by_place_or_by_row() {
    check(&[
        ("SELECT sum(X9 IS TRUE) FROM t", "0", x9(1)),
        (
            "SELECT sum(X9 IS TRUE), sum(X9 IS TRUE) FROM t",
            "0,0",
            x9(2),
        ),
        ("SELECT sum(IF(X9, 1, 0)) FROM t", "0", x9(3)),
        ("SELECT count(NOT X9 OR NULL) FROM t", "3", x9(1)),
        (
            "SELECT sum(X9 IS TRUE) FROM t WHERE i > 100",
            "NULL",
            vec![],
        ),
        (
            "SELECT sum(x'00' IS TRUE), sum(IF(b'0', 1, 0)), sum(x'41' IS TRUE) FROM t",
            "0,0,3",
            vec![],
        ),
    ]);
}

#[test]
fn order_and_group_by_skip_a_constant_item() {
    check(&[
        ("SELECT i FROM t ORDER BY X9 IS TRUE, i", "1|2|3", vec![]),
        ("SELECT i FROM t ORDER BY NOT X9, i", "1|2|3", vec![]),
        ("SELECT i FROM t ORDER BY IF(X9, i, -i)", "3|2|1", x9(3)),
        (
            "SELECT X9 IS TRUE, count(*) FROM t GROUP BY X9 IS TRUE",
            "0,3",
            x9(1),
        ),
        (
            "SELECT count(*) FROM t GROUP BY i > 1 AND X9 ORDER BY 1",
            "3",
            x9(1),
        ),
    ]);
}

fn updated(e: &mut Engine, sql: &str) -> Result<String, String> {
    let sql = sql.replace("X9", X9);
    e.execute(&sql).map_err(|err| err.to_string())?;
    Ok(rows(e, "SELECT i FROM t ORDER BY i"))
}

#[test]
fn update_set_reads_by_place() {
    for (sql, want, warned) in [
        ("UPDATE t SET i = i + (X9 IS TRUE)", "1|2|3", 1),
        ("UPDATE t SET i = IF(X9, i, i)", "1|2|3", 3),
        (
            "UPDATE t SET i = i + (X9 IS TRUE) + (X9 IS TRUE)",
            "1|2|3",
            2,
        ),
        ("UPDATE t SET i = (1 OR X9) * i", "1|2|3", 0),
        ("UPDATE t SET i = i * 10 + (x'00' IS TRUE)", "10|20|30", 0),
    ] {
        let mut e = my();
        assert_eq!(updated(&mut e, sql).as_deref(), Ok(want), "{sql}");
        let mut e = my();
        e.execute(&sql.replace("X9", X9)).unwrap();
        assert_eq!(warnings(&e), x9(warned), "{sql}");
        let mut e = my();
        e.execute("SET sql_mode = 'STRICT_TRANS_TABLES'").unwrap();
        let got = updated(&mut e, sql);
        if warned == 0 {
            assert_eq!(got.as_deref(), Ok(want), "strict {sql}");
        } else {
            let err = got.unwrap_err();
            assert!(err.contains(X9W), "strict {sql}: {err}");
            assert_eq!(rows(&mut e, "SELECT i FROM t ORDER BY i"), "1|2|3");
        }
    }
}

#[test]
fn other_binary_strings_are_still_read_by_their_characters() {
    let mut e = my();
    e.execute("DELETE FROM t WHERE i = 3").unwrap();
    assert_eq!(
        rows(&mut e, "SELECT i, vb IS TRUE FROM t ORDER BY i"),
        "1,1|2,0"
    );
    assert_eq!(
        warnings(&e),
        ["1292 Truncated incorrect DOUBLE value: 'abc'"]
    );
    assert_eq!(rows(&mut e, "SELECT CAST('abc' AS BINARY) IS TRUE"), "0");
    assert_eq!(
        warnings(&e),
        ["1292 Truncated incorrect DOUBLE value: 'abc'"]
    );
}

#[test]
fn set_reads_its_literal() {
    for (set, want, warned) in [
        ("SET @v = (x'00' IS TRUE)", "0", 0),
        ("SET @v = IF(b'0', 1, 0)", "0", 0),
        ("SET @v = (X9 IS TRUE)", "0", 1),
        ("SET @v = NOT X9", "1", 1),
    ] {
        let mut e = my();
        e.execute(&set.replace("X9", X9)).unwrap();
        assert_eq!(warnings(&e), x9(warned), "{set}");
        assert_eq!(rows(&mut e, "SELECT @v"), want, "{set}");
    }
}

/// A literal too wide to read is not read ahead of the rows when an
/// expression over it is compiled: over a table with no rows nothing
/// warns, and over three rows the condition of IF warns once a row.
#[test]
fn a_compiled_expression_reads_no_literal_ahead_of_its_rows() {
    let mut e = my();
    e.execute("CREATE TABLE e (i int, j int)").unwrap();
    for sql in [
        "SELECT i FROM e WHERE i = IF(X9, 1, 0)",
        "SELECT i, IF(X9, 1, 0) FROM e",
        "SELECT i FROM e WHERE i + IF(X9, 1, 0) > 100",
        "SELECT i, NOT X9 FROM e",
        "SELECT i, NOT X9 FROM t WHERE i > 100",
        "SELECT i, (X9 IS TRUE) + i FROM t WHERE i > 100",
    ] {
        assert_eq!(rows(&mut e, sql), "", "{sql}");
        assert_eq!(warnings(&e), Vec::<String>::new(), "{sql}");
    }
    let sql = "SELECT i, i + IF(X9, 1, 0) FROM t ORDER BY i";
    assert_eq!(rows(&mut e, sql), "1,1|2,2|3,3");
    assert_eq!(warnings(&e), x9(3));
    assert_eq!(
        rows(&mut e, "SELECT i, NOT X9 FROM t ORDER BY i"),
        "1,1|2,1|3,1"
    );
    assert_eq!(warnings(&e), x9(1));
}

/// A statement a release before 9.2.0 logged replays reading every such
/// literal as true, as that release ran it.
#[test]
fn an_older_release_statement_reads_a_literal_as_before() {
    let mut e = my();
    e.replay_as_older_release(true);
    e.execute("UPDATE t SET i = i * 10 + (x'00' IS TRUE)")
        .unwrap();
    e.replay_as_older_release(false);
    assert_eq!(rows(&mut e, "SELECT i FROM t ORDER BY i"), "11|21|31");
    e.execute("UPDATE t SET i = i + (x'00' IS TRUE)").unwrap();
    assert_eq!(rows(&mut e, "SELECT i FROM t ORDER BY i"), "11|21|31");
}

/// EXPLAIN prints the plan of a statement whose literal is too wide to
/// read, and no mark that stands for it.
#[test]
fn explain_prints_no_mark_of_a_wide_literal() {
    let mut e = my();
    for sql in [
        "EXPLAIN SELECT i FROM t WHERE i > 1 AND NOT X9",
        "EXPLAIN SELECT i, X9 IS TRUE FROM t WHERE IF(X9, i, 0) > 0",
        "EXPLAIN UPDATE t SET i = i + (X9 IS TRUE) WHERE i > 1",
    ] {
        let plan = rows(&mut e, sql);
        assert!(
            !plan.contains('\u{1}') && !plan.contains("hex:"),
            "{sql}: {plan}"
        );
    }
}
