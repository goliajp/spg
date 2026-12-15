//! An expression holding a hexadecimal literal of more than eight bytes,
//! written again as a GROUP BY or ORDER BY item, by its position or under
//! DISTINCT, is the same expression under MySQL 9.7.4's default `sql_mode`
//! (ONLY_FULL_GROUP_BY): the statement runs and the literal warns 1292 once
//! for both copies. A copy in HAVING is read apart. An ORDER BY or GROUP BY
//! item without a column reads its literal only when the item is not
//! constant. `x''` holds no byte and reads as false.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

const X9: &str = "0x010203040506070809";
const Y9: &str = "0x0a0b0c0d0e0f101112";
const X17: &str = "0x0102030405060708090a0b0c0d0e0f1011";

/// A MySQL session in `mode` whose `t` holds 1, 2, 3 and `u (a, b)` nothing.
fn my(mode: &str) -> Engine {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "SET sql_mode = ''",
        "CREATE TABLE t (i int)",
        "CREATE TABLE u (a int, b int)",
        "INSERT INTO t VALUES (1), (2), (3)",
        mode,
    ] {
        e.execute(sql).unwrap();
    }
    e
}

const DEFAULT: &str = "SET sql_mode = DEFAULT";

fn cell(v: &Value<'_>) -> String {
    match v {
        Value::Null => "NULL".into(),
        Value::Bool(b) => u8::from(*b).to_string(),
        other => spg_engine::eval::value_to_text(other),
    }
}

/// The rows, `,` between values and `|` between rows, `ok` for none, or
/// the error's text; then how many 1292 of `X9`, `Y9` or `X17` the statement gave.
fn answer(e: &mut Engine, sql: &str) -> (String, usize) {
    let sql = sql.replace("X17", X17).replace("X9", X9).replace("Y9", Y9);
    let got = match e.execute(&sql) {
        Ok(QueryResult::Rows { rows, .. }) => rows
            .iter()
            .map(|r| r.values.iter().map(cell).collect::<Vec<_>>().join(","))
            .collect::<Vec<_>>()
            .join("|"),
        Ok(_) => "ok".into(),
        Err(err) => err.to_string(),
    };
    let warned = e
        .mysql_warnings()
        .iter()
        .inspect(|w| {
            assert_eq!(w.code, 1292, "{sql}: {}", w.message);
            assert!(
                w.message.contains("'x'0102030405060708")
                    || w.message.contains("'x'0a0b0c0d0e0f101112"),
                "{}",
                w.message
            );
        })
        .count();
    (got, warned)
}

fn check(mode: &str, cases: &[(&str, &str, usize)]) {
    for (sql, want, warned) in cases {
        let mut e = my(mode);
        assert_eq!(
            answer(&mut e, sql),
            ((*want).into(), *warned),
            "{mode}: {sql}"
        );
    }
}

const P: &str = "i > 1 OR X9";

#[test]
fn a_repeated_expression_is_grouped_as_itself() {
    let grouped = |sql: &str| sql.replace("PX", P);
    let cases = [
        "SELECT PX AS p, count(*) FROM t GROUP BY PX ORDER BY p",
        "SELECT PX AS p, count(*) FROM t GROUP BY 1 ORDER BY p",
        "SELECT PX AS p, count(*) FROM t GROUP BY p ORDER BY p",
        "SELECT PX AS p, count(*) FROM t GROUP BY PX ORDER BY PX",
        "SELECT PX AS p, count(*) FROM t GROUP BY PX, PX ORDER BY p",
        "SELECT PX, count(*) FROM t GROUP BY PX ORDER BY 1",
    ]
    .map(grouped);
    let mut all: Vec<(&str, &str, usize)> =
        cases.iter().map(|s| (s.as_str(), "0,1|1,2", 1)).collect();
    let wide = "SELECT i > 1 OR X17 AS p, count(*) FROM t GROUP BY i > 1 OR X17 ORDER BY p";
    let sum = "SELECT (NOT X9) + i AS p, count(*) FROM t GROUP BY (NOT X9) + i ORDER BY p";
    let by_one = "SELECT (NOT X9) + i AS p, count(*) FROM t GROUP BY 1 ORDER BY p";
    all.extend([
        (wide, "0,1|1,2", 1),
        (sum, "2,1|3,1|4,1", 1),
        (by_one, "2,1|3,1|4,1", 1),
    ]);
    // MySQL reads these copies apart and warns twice
    let twice = grouped("SELECT PX AS p, PX AS q, count(*) FROM t GROUP BY PX ORDER BY p");
    let ordered = grouped("SELECT count(*) FROM t GROUP BY PX ORDER BY PX");
    all.extend([
        (twice.as_str(), "0,0,1|1,1,2", 1),
        (ordered.as_str(), "1|2", 1),
    ]);
    // MySQL refuses a part of a select list item matched to a GROUP BY item
    // (1055) whatever it holds; SPG groups by the part, here as before
    let part = grouped("SELECT (PX) + 1 AS p, count(*) FROM t GROUP BY PX ORDER BY p");
    let times = "SELECT ((NOT X9) + i) * 2 AS p, count(*) FROM t GROUP BY (NOT X9) + i ORDER BY p";
    all.extend([(part.as_str(), "1,1|2,2", 1), (times, "4,1|6,1|8,1", 1)]);
    check(DEFAULT, &all);
    let mut e = my(DEFAULT);
    let other = "SELECT i > 1 OR X9, count(*) FROM t GROUP BY i > 1 OR 0x0a0b0c0d0e0f101112";
    assert!(answer(&mut e, other).0.contains("only_full_group_by"));
}

#[test]
fn distinct_and_order_by_repeat_the_select_list() {
    let p = |sql: &str| sql.replace("PX", P);
    let distinct = p("SELECT DISTINCT PX FROM t ORDER BY PX");
    let ordered = p("SELECT PX AS p FROM t ORDER BY PX, i");
    let sum = "SELECT DISTINCT (NOT X9) + i FROM t ORDER BY (NOT X9) + i";
    check(
        DEFAULT,
        &[
            (&distinct, "0|1", 1),
            (&ordered, "0|1|1", 1),
            (sum, "2|3|4", 1),
        ],
    );
}

#[test]
fn having_reads_its_own_copy() {
    let p = |sql: &str| sql.replace("PX", P);
    let own = p("SELECT i, PX AS p, count(*) FROM t GROUP BY i, PX HAVING (PX) >= 0 ORDER BY i");
    check(DEFAULT, &[(&own, "1,0,1|2,1,1|3,1,1", 2)]);
    let mut e = my(DEFAULT);
    let ungrouped = p("SELECT PX AS p, count(*) FROM t GROUP BY PX HAVING (PX) ORDER BY p");
    assert!(
        answer(&mut e, &ungrouped)
            .0
            .contains("Unknown column 'i' in 'having clause'")
    );
}

#[test]
fn insert_select_of_a_repeated_expression() {
    let p = |sql: &str| sql.replace("PX", P);
    let rows = "SELECT a, b FROM u ORDER BY a";
    let by_name = p("INSERT INTO u SELECT PX, count(*) FROM t GROUP BY PX");
    let by_one = p("INSERT INTO u SELECT PX, count(*) FROM t GROUP BY 1");
    let distinct = "INSERT INTO u SELECT DISTINCT (NOT X9) + i, 0 FROM t ORDER BY (NOT X9) + i";
    for (sql, after) in [
        (by_name.as_str(), "0,1|1,2"),
        (by_one.as_str(), "0,1|1,2"),
        (distinct, "2,0|3,0|4,0"),
    ] {
        let mut e = my("SET sql_mode = 'ONLY_FULL_GROUP_BY'");
        assert_eq!(answer(&mut e, sql), ("ok".into(), 1), "{sql}");
        assert_eq!(answer(&mut e, rows).0, after, "{sql}");
        let mut e = my(DEFAULT);
        let (got, _) = answer(&mut e, sql);
        assert!(
            got.contains("Truncated incorrect BINARY value"),
            "{sql}: {got}"
        );
        assert_eq!(answer(&mut e, rows).0, "", "{sql}");
    }
}

#[test]
fn an_item_without_a_column_reads_by_what_it_calls() {
    let order = |item: &str| format!("SELECT i FROM t ORDER BY {item}, i");
    let cases = [
        ("NOT X9", 0),
        ("IF(X9, 1, 0)", 0),
        ("IF(X9, @v, 0)", 0),
        ("IF(X9, connection_id(), 0)", 0),
        ("IF(X9, rand(), 0)", 3),
        ("IF(X9, rand(1), 0)", 3),
        ("CASE WHEN X9 THEN rand() ELSE 0 END", 3),
        ("IF(X9, uuid(), 0)", 3),
        ("IF(X9, uuid_short(), 0)", 3),
        ("IF(X9, sleep(0), 0)", 3),
        ("IF(X9, random_bytes(2), 0)", 3),
        ("IF(X9, 1, 0) + rand() * 0", 3),
        ("IF(X9, (SELECT max(i) FROM t WHERE rand() >= 0), 0)", 3),
        ("(NOT X9) OR rand() > 2", 1),
        ("IF(X9, (SELECT max(i) FROM t), 0)", 1),
        ("CASE WHEN X9 THEN (SELECT max(i) FROM t) ELSE 0 END", 1),
        ("(NOT X9) + (SELECT max(i) FROM t)", 1),
    ];
    for (item, warned) in cases {
        let mut e = my("SET @v = 1");
        assert_eq!(
            answer(&mut e, &order(item)),
            ("1|2|3".into(), warned),
            "{item}"
        );
    }
    let mut e = my("SET sql_mode = ''");
    let sql = "SELECT count(*) FROM t GROUP BY IF(X9, (SELECT max(i) FROM t), 0)";
    assert_eq!(answer(&mut e, sql), ("3".into(), 1));
}

#[test]
fn an_empty_hex_literal_is_false() {
    let mut e = my("SET sql_mode = ''");
    let truths = "SELECT x'' IS TRUE, x'' IS FALSE, NOT x'', x'' IS UNKNOWN";
    assert_eq!(answer(&mut e, truths), ("0,1,1,0".into(), 0));
    let picks =
        "SELECT IF(x'', 1, 2), CASE WHEN x'' THEN 1 ELSE 2 END, x'' OR 0, x'' AND 1, x'' XOR 1";
    assert_eq!(answer(&mut e, picks), ("2,2,0,0,1".into(), 0));
    let bits = "SELECT b'' IS TRUE, 0x00 IS TRUE, x'00' OR 0";
    assert_eq!(answer(&mut e, bits), ("0,0,0".into(), 0));
}

fn copy_session() -> Engine {
    let mut e = my("SET sql_mode = ''");
    for sql in [
        "DROP TABLE u",
        "CREATE TABLE u (i int, j int)",
        "INSERT INTO u VALUES (-1, 0), (1, 1), (0, 2)",
        "CREATE TABLE ts (i int)",
        "INSERT INTO ts VALUES (-1), (1), (2)",
    ] {
        e.execute(sql).unwrap();
    }
    e
}

#[test]
fn grouping_recognizes_a_repeated_in_operand() {
    let p = "(i > 0 OR X9) IN (SELECT 1 = 1)";
    let sql = format!("SELECT {p} AS p, count(*) FROM ts GROUP BY {p} ORDER BY p");
    let positive = sql.replace("FROM ts", "FROM t");
    assert_eq!(answer(&mut copy_session(), &positive), ("1,3".into(), 0));
    // explicit copies share a read in SPG; MySQL warns for each
    assert_eq!(answer(&mut copy_session(), &sql), ("0,1|1,2".into(), 1));
}

#[test]
fn grouping_recognizes_repeated_row_in_operands() {
    let p = "(i > 0 OR X9, 1) IN (SELECT 1 = 1, 1)";
    let sql = format!("SELECT {p} AS p, count(*) FROM ts GROUP BY {p} ORDER BY p");
    assert_eq!(answer(&mut copy_session(), &sql), ("0,1|1,2".into(), 1));
    let sql = format!(
        "SELECT (i > 0 OR X9) AS a, {p} AS b, count(*) FROM ts GROUP BY (i > 0 OR X9) ORDER BY a"
    );
    assert_eq!(answer(&mut copy_session(), &sql), ("0,0,1|1,1,2".into(), 1));
}

#[test]
fn an_in_operand_can_repeat_a_grouping_key() {
    let p = "i > 0 OR X9";
    let order = format!(
        "SELECT ({p}) AS a, count(*) FROM ts GROUP BY ({p}) ORDER BY ({p}) IN (SELECT 1 = 1)"
    );
    let select = format!(
        "SELECT ({p}) AS a, ({p}) IN (SELECT 1 = 1) AS b, count(*) FROM ts GROUP BY ({p}) ORDER BY a"
    );
    assert_eq!(answer(&mut copy_session(), &order), ("0,1|1,2".into(), 1));
    assert_eq!(
        answer(&mut copy_session(), &select),
        ("0,0,1|1,1,2".into(), 1)
    );
}

#[test]
fn grouping_recognizes_a_repeated_correlated_scalar_subquery() {
    let subquery = "(SELECT max(u.j) FROM u WHERE u.j = t.i OR X9)";
    let sql = format!("SELECT {subquery} AS s, count(*) FROM t GROUP BY {subquery} ORDER BY s");
    assert_eq!(
        answer(&mut copy_session(), &sql),
        ("NULL,1|1,1|2,1".into(), 1)
    );
}

#[test]
fn distinct_recognizes_a_repeated_correlated_exists() {
    let subquery = "EXISTS(SELECT 1 FROM u WHERE u.j = ts.i AND (i > 0 OR X9))";
    let sql = format!("SELECT DISTINCT {subquery} AS e FROM ts ORDER BY {subquery}");
    assert_eq!(answer(&mut copy_session(), &sql), ("0|1".into(), 1));
}

#[test]
fn complete_copies_pair_two_different_literals_in_order() {
    let subquery = "(SELECT IF(X9 OR Y9, 1, 0) FROM u WHERE u.j = ts.i)";
    let sql = format!("SELECT {subquery} AS e, count(*) FROM ts GROUP BY {subquery} ORDER BY e");
    let mut e = copy_session();
    assert_eq!(answer(&mut e, &sql), ("NULL,1|0,2".into(), 2));
    for literal in [X9, Y9] {
        let literal = literal.trim_start_matches("0x");
        assert_eq!(
            e.mysql_warnings()
                .iter()
                .filter(|w| w.message.contains(literal))
                .count(),
            1,
            "{literal}"
        );
    }
}

#[test]
fn inner_and_outer_queries_read_their_independent_literals() {
    let inner = "EXISTS(SELECT 1 FROM u WHERE i > 0 OR X9)";
    let outer = "i > 0 OR X9";
    let sql = format!("SELECT {inner} AS e, count(*) FROM ts GROUP BY ({outer}) ORDER BY count(*)");
    assert_eq!(answer(&mut copy_session(), &sql), ("1,1|1,2".into(), 2));
    let sql =
        format!("SELECT ({outer}) AS p, count(*) FROM ts GROUP BY ({outer}) ORDER BY {inner}, p");
    assert_eq!(answer(&mut copy_session(), &sql), ("0,1|1,2".into(), 2));
}

#[test]
fn order_by_reads_a_part_of_its_expression_separately() {
    let sql = "SELECT NOT X9 AS a, i FROM t ORDER BY i + (NOT X9)";
    assert_eq!(answer(&mut my(DEFAULT), sql), ("1,1|1,2|1,3".into(), 2));
    let sql = "SELECT count(*) FROM t GROUP BY i > 1 OR X9 ORDER BY (i > 1 OR X9) + 1";
    assert_eq!(answer(&mut copy_session(), sql).0, "1|2");
    let sql = "SELECT (i > 1 OR X9) AS p, ((i > 1 OR X9) + 1) AS q, count(*) FROM t \
               GROUP BY (i > 1 OR X9) ORDER BY (i > 1 OR X9) + 1";
    assert_eq!(answer(&mut copy_session(), sql).0, "0,1,1|1,2,2");
}
