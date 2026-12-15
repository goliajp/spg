//! Where MySQL 9.7.4 reads a hexadecimal literal of more than eight bytes
//! as a truth value, outside the constant operands of a condition: an
//! operand of IS, NOT, AND, OR or XOR once for the place it is written in,
//! the condition of IF or CASE WHEN once a row, and neither when no row
//! reaches it. Each read is 0 with warning 1292, and in a write under a
//! strict `sql_mode` the error. No text made to be logged or parsed again
//! holds the engine's own note of such a literal.

use spg_engine::{Engine, QueryResult, mysql_logged_text};
use spg_storage::Value;

const X9: &str = "0x010203040506070809";
const Y9: &str = "0x0A0B0C0D0E0F101112";

/// `t` holds 1, 2, 3, `e` no row and `k` the pair (1, 1).
fn my(strict: bool) -> Engine {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "SET sql_mode = ''",
        "CREATE TABLE t (i int)",
        "CREATE TABLE e (i int)",
        "CREATE TABLE k (id int primary key, v int)",
        "INSERT INTO t VALUES (1), (2), (3)",
        "INSERT INTO k VALUES (1, 1)",
    ] {
        e.execute(sql).unwrap();
    }
    if strict {
        e.execute("SET sql_mode = 'STRICT_TRANS_TABLES'").unwrap();
    }
    e
}

fn cell(v: &Value<'_>) -> String {
    match v {
        Value::Null => "NULL".into(),
        Value::Bool(b) => u8::from(*b).to_string(),
        other => spg_engine::eval::value_to_text(other),
    }
}

fn written(sql: &str) -> String {
    sql.replace("X9", X9).replace("Y9", Y9)
}

/// The rows `sql` answers, `,` between values and `|` between rows, `ok`
/// for a statement with none, or the error's text.
fn answer(e: &mut Engine, sql: &str) -> String {
    match e.execute(&written(sql)) {
        Ok(QueryResult::Rows { rows, .. }) => rows
            .iter()
            .map(|r| r.values.iter().map(cell).collect::<Vec<_>>().join(","))
            .collect::<Vec<_>>()
            .join("|"),
        Ok(_) => "ok".into(),
        Err(err) => err.to_string(),
    }
}

/// The literals the last statement warned of, in order.
fn warned(e: &Engine) -> Vec<&'static str> {
    e.mysql_warnings()
        .iter()
        .map(|w| {
            assert_eq!(w.code, 1292, "{}", w.message);
            [("X9", X9), ("Y9", Y9)]
                .into_iter()
                .find(|(_, hex)| {
                    let hex = hex[2..].to_ascii_lowercase();
                    w.message == format!("Truncated incorrect BINARY value: 'x'{hex}''")
                })
                .unwrap_or_else(|| panic!("{}", w.message))
                .0
        })
        .collect()
}

/// `(sql, what it answers, the literals it warns of, what is read after)`,
/// the answer `!` an error naming `X9`.
type Case<'a> = (&'a str, &'a str, &'a [&'a str], Option<(&'a str, &'a str)>);

fn check(strict: bool, cases: &[Case<'_>]) {
    for (sql, want, warnings, after) in cases {
        let mut e = my(strict);
        let got = answer(&mut e, sql);
        if *want == "!" {
            let message = format!("Truncated incorrect BINARY value: 'x'{}''", &X9[2..]);
            assert!(got.contains(&message), "strict={strict} {sql}: {got}");
        } else {
            assert_eq!(got, *want, "strict={strict} {sql}");
            assert_eq!(warned(&e), *warnings, "strict={strict} {sql}");
        }
        if let Some((query, rows)) = after {
            assert_eq!(answer(&mut e, query), *rows, "strict={strict} {sql}");
        }
    }
}

const T: &str = "SELECT i FROM t ORDER BY i";
const K: &str = "SELECT id, v FROM k ORDER BY id";

#[test]
fn insert_reads_by_place() {
    let on = |id: u8, v: &str| {
        format!("INSERT INTO k VALUES ({id}, {id}) ON DUPLICATE KEY UPDATE v = {v}")
    };
    let (add, pick) = ("v + (NOT X9)", "IF(X9, 5, 7)");
    check(
        false,
        &[
            (&on(1, add), "ok", &["X9"], Some((K, "1,2"))),
            (&on(1, pick), "ok", &["X9"], Some((K, "1,7"))),
            (&on(2, add), "ok", &[], Some((K, "1,1|2,2"))),
            (
                "INSERT INTO t VALUES (NOT X9)",
                "ok",
                &["X9"],
                Some((T, "1|1|2|3")),
            ),
            (
                "INSERT INTO t VALUES (IF(X9, 5, 7))",
                "ok",
                &["X9"],
                Some((T, "1|2|3|7")),
            ),
        ],
    );
    check(
        true,
        &[
            (&on(1, add), "!", &[], Some((K, "1,1"))),
            (&on(1, pick), "!", &[], Some((K, "1,1"))),
            (&on(2, add), "ok", &[], Some((K, "1,1|2,2"))),
            (
                "INSERT INTO t SELECT i + (NOT X9) FROM t",
                "!",
                &[],
                Some((T, "1|2|3")),
            ),
            (
                "INSERT INTO t VALUES (NOT X9)",
                "!",
                &[],
                Some((T, "1|2|3")),
            ),
        ],
    );
}

#[test]
fn set_reads_by_place() {
    let v = |want| Some(("SELECT @v", want));
    check(
        false,
        &[
            ("SET @v = NOT X9", "ok", &["X9"], v("1")),
            ("SET @v = concat(1 = 1, 'z')", "ok", &[], v("1z")),
            ("SET @v = IF(X9, 5, 7)", "ok", &["X9"], v("7")),
        ],
    );
    check(true, &[("SET @v = NOT X9", "ok", &["X9"], v("1"))]);
}

#[test]
fn rows_decide_the_other_places() {
    let each: &[&str] = &["X9", "X9", "X9"];
    let t = |want| Some((T, want));
    check(
        false,
        &[
            ("SELECT (NOT X9) + (NOT Y9)", "2", &["X9", "Y9"], None),
            ("SELECT (NOT X9) + (NOT X9)", "2", &["X9", "X9"], None),
            ("SELECT IF(X9, i, 0) FROM t ORDER BY i", "0|0|0", each, None),
            (
                "SELECT CASE WHEN X9 THEN i ELSE 0 END FROM t ORDER BY i",
                "0|0|0",
                each,
                None,
            ),
            ("SELECT i FROM t ORDER BY NOT X9, i", "1|2|3", &[], None),
            (
                "SELECT i FROM t ORDER BY IF(X9, 1, 0), i",
                "1|2|3",
                &[],
                None,
            ),
            ("SELECT count(*) FROM t GROUP BY NOT X9", "3", &[], None),
            ("UPDATE t SET i = i + (NOT X9)", "ok", &["X9"], t("2|3|4")),
            ("UPDATE t SET i = IF(X9, i, 0)", "ok", each, t("0|0|0")),
            (
                "CREATE TABLE u AS SELECT i + (NOT X9) AS j FROM t",
                "ok",
                &["X9"],
                Some(("SELECT j FROM u ORDER BY j", "2|3|4")),
            ),
            (
                "SELECT (NOT X9) + i FROM t ORDER BY i",
                "2|3|4",
                &["X9"],
                None,
            ),
            (
                "SELECT i FROM t WHERE IF(X9, i, 1) > 0 ORDER BY i",
                "1|2|3",
                each,
                None,
            ),
            (
                "SELECT i FROM t WHERE CASE WHEN X9 THEN i ELSE 1 END > 0 ORDER BY i",
                "1|2|3",
                each,
                None,
            ),
            (
                "SELECT i FROM t WHERE i + (NOT X9) > 0 ORDER BY i",
                "1|2|3",
                &["X9"],
                None,
            ),
            ("SELECT IF(X9, 1, 0) FROM t", "0|0|0", each, None),
            ("SELECT i FROM e WHERE i + (NOT X9) > 0", "", &[], None),
            ("SELECT IF(X9, i, 0) FROM e", "", &[], None),
            (
                "SELECT i FROM t WHERE i > 100 AND i + (NOT X9) > 0",
                "",
                &[],
                None,
            ),
            (
                "SELECT i FROM t WHERE 0 AND i + (NOT X9) > 0",
                "",
                &[],
                None,
            ),
            (
                "SELECT i FROM t WHERE (NOT X9) = (rand() >= 0) ORDER BY i",
                "1|2|3",
                &["X9"],
                None,
            ),
            (
                "SELECT i FROM t WHERE (i > 1 AND NOT X9) IS TRUE ORDER BY i",
                "2|3",
                &["X9"],
                None,
            ),
            (
                "SELECT i FROM t WHERE IF(i > 1, NOT X9, 1) ORDER BY i",
                "1|2|3",
                &["X9"],
                None,
            ),
        ],
    );
    let mut e = my(false);
    e.execute("SET @w = 1").unwrap();
    let sql = "SELECT i FROM t WHERE (NOT X9) = @w ORDER BY i";
    assert_eq!(answer(&mut e, sql), "1|2|3");
    assert_eq!(warned(&e), ["X9"]);
    check(
        true,
        &[
            ("UPDATE t SET i = i + (NOT X9)", "!", &[], t("1|2|3")),
            ("UPDATE t SET i = IF(X9, i, 0)", "!", &[], t("1|2|3")),
            ("SELECT IF(X9, i, 0) FROM t ORDER BY i", "0|0|0", each, None),
            (
                "UPDATE t SET i = i + 1 WHERE IF(X9, i, 1) > 0",
                "!",
                &[],
                t("1|2|3"),
            ),
            (
                "UPDATE t SET i = i + 1 WHERE i + (NOT X9) > 0",
                "!",
                &[],
                t("1|2|3"),
            ),
            ("UPDATE e SET i = i + (NOT X9)", "ok", &[], None),
            (
                "UPDATE t SET i = i + 1 WHERE i > 100 AND i + (NOT X9) > 0",
                "ok",
                &[],
                t("1|2|3"),
            ),
            (
                "UPDATE t SET i = i + 1 WHERE i > 100 AND IF(i > 1, NOT X9, 1)",
                "ok",
                &[],
                t("1|2|3"),
            ),
        ],
    );
}

/// `sql` run in a fresh session of `mode`, with what the tables then hold.
fn effect(mode: &str, sql: &str) -> Vec<String> {
    let mut e = my(false);
    e.execute(mode).unwrap();
    let mut seen = vec![answer(&mut e, sql), format!("{:?}", e.mysql_warnings())];
    for read in [T, K, "SELECT @v"] {
        seen.push(answer(&mut e, read));
    }
    seen
}

const MARKED: [&str; 16] = [
    "WITH c AS (SELECT NOT X9 AS a) SELECT a FROM c",
    "SELECT a FROM (SELECT i + (NOT X9) AS a FROM t) d",
    "SELECT t.i FROM t JOIN k ON t.i = k.id AND (NOT X9)",
    "SELECT i FROM t WHERE i > 1 AND NOT X9",
    "SELECT i FROM t GROUP BY i HAVING count(*) > 0 AND NOT X9",
    "SELECT i FROM t ORDER BY IF(X9, i, -i)",
    "SELECT NOT X9, CASE WHEN X9 THEN 1 ELSE 0 END FROM t",
    "SELECT (SELECT max(id) FROM k WHERE NOT X9) FROM t",
    "SELECT i FROM t WHERE i IN (SELECT id FROM k WHERE v > 0 OR X9)",
    "SELECT i FROM t UNION ALL SELECT id FROM k WHERE X9 IS TRUE",
    "SELECT sum(i) OVER (PARTITION BY i + (NOT X9) ORDER BY IF(X9, i, -i)) FROM t",
    "INSERT INTO k SELECT i, NOT X9 FROM t ON DUPLICATE KEY UPDATE v = v + (NOT X9)",
    "INSERT INTO k VALUES (5, NOT X9)",
    "UPDATE t SET i = IF(X9, i, 0) WHERE i > 1 XOR X9",
    "DELETE FROM t WHERE i > 1 AND NOT X9",
    "SET @v = NOT X9",
];

/// The text `sql` prepared is logged as: the statement's own rendering has
/// a note, and this none.
fn logged(e: &Engine, sql: &str) -> String {
    let stmt = e.prepare(sql).unwrap();
    assert!(stmt.to_string().contains("\u{1}hex:"), "no note in: {sql}");
    let text = mysql_logged_text(&stmt);
    let noted = text.contains('\u{1}') || text.contains("hex:");
    assert!(!noted, "a note in the log of: {sql}");
    text
}

/// A prepared statement renders with a note on each literal too wide to
/// read. The text it is logged as holds none, does what the statement does
/// and is read back as it, whatever a backslash in a string is.
#[test]
fn logged_text_carries_no_mark() {
    for mode in ["SET sql_mode = ''", "SET sql_mode = 'NO_BACKSLASH_ESCAPES'"] {
        let mut e = my(false);
        e.execute(mode).unwrap();
        // the second's characters are the number 123456789
        for (sql, hex) in MARKED
            .iter()
            .flat_map(|sql| [(sql, X9), (sql, "x'313233343536373839'")])
        {
            let sql = sql.replace("X9", hex);
            let text = logged(&e, &sql);
            // a clause with no key named renders as ON CONFLICT, which needs one
            if !sql.contains("ON DUPLICATE KEY") {
                assert_eq!(effect(mode, &text), effect(mode, &sql), "{mode}: {text}");
            }
            let again = e.prepare(&text).unwrap();
            assert_eq!(mysql_logged_text(&again), text);
            let read = again.to_string().contains("\u{1}hex:");
            assert!(read, "read otherwise: {text}");
        }
        // this one's rendering is not a CREATE TABLE, so it is only parsed
        let sql = written("CREATE TABLE u AS SELECT i + (NOT X9) AS j FROM t");
        e.prepare(&logged(&e, &sql)).unwrap();
    }
}

/// A SET a release before 9.2.0 logged gives the variable the value that
/// release gave it.
#[test]
fn an_older_release_set_reads_as_before() {
    for (expr, older, now) in [
        ("NOT X9", "0", "1"),
        ("concat(1 = 1, 'z')", "1z", "1z"),
        ("greatest(1 = 1, 'z')", "1", "z"),
    ] {
        for (replayed, want) in [(true, older), (false, now)] {
            let mut e = my(false);
            e.replay_as_older_release(replayed);
            assert_eq!(answer(&mut e, &format!("SET @v = {expr}")), "ok");
            e.replay_as_older_release(false);
            assert_eq!(answer(&mut e, "SELECT @v"), want, "older={replayed} {expr}");
        }
    }
}
