//! 9.2.0 — a whole-row reference to the side an outer join padded is NULL,
//! as PostgreSQL 18.6 has it, not a row whose fields are all NULL: `count(b)`
//! does not count it, `array_agg(b)` holds NULL, `b IS NULL` is true in a
//! WHERE and an aggregate as in a select list. A real row of NULLs is still
//! a row. `t.* IS NULL` in a select list is the whole row in an expression.
//!
//! Each statement's expected text is PostgreSQL 18.6's output for it, as
//! psql prints it unaligned: rows `|`-joined with `t` / `f` and NULL empty,
//! an error as `ERROR:  <SQLSTATE>: <message>`, a command by its tag.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn shown(v: &Value<'_>) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => String::from(if *b { "t" } else { "f" }),
        other => spg_engine::eval::value_to_text(other),
    }
}

fn run(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => rows
            .iter()
            .map(|r| r.values.iter().map(shown).collect::<Vec<_>>().join("|"))
            .collect::<Vec<_>>()
            .join("\n"),
        Ok(_) => String::new(),
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            format!("ERROR:  {code}: {msg}")
        }
    }
}

#[test]
fn a_padded_side_reads_as_null() {
    let mut e = Engine::new();
    for (sql, want) in CASES {
        let got = run(&mut e, sql);
        let tag = want.starts_with(|c: char| c.is_ascii_uppercase())
            && want
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == ' ');
        if tag {
            assert!(!got.starts_with("ERROR"), "{sql}: {got}");
        } else {
            assert_eq!(&got, want, "{sql}");
        }
    }
}

const CASES: &[(&str, &str)] = &[
    ("CREATE TABLE a (x int)", "CREATE TABLE"),
    ("CREATE TABLE b (y int, z text)", "CREATE TABLE"),
    ("INSERT INTO a VALUES (1), (2)", "INSERT 0 2"),
    ("INSERT INTO b VALUES (1, 'p'), (NULL, NULL)", "INSERT 0 2"),
    (
        "SELECT count(b.*), count(b), count(*) FROM a LEFT JOIN b ON b.y = a.x",
        "1|1|2",
    ),
    ("SELECT count(b) FROM a LEFT JOIN b ON true", "4"),
    (
        "SELECT a.x, b IS NULL, b.* IS NULL, b IS NOT NULL, row_to_json(b), b::text, coalesce(b::text, 'none') FROM a LEFT JOIN b ON b.y = a.x ORDER BY 1",
        "1|f|f|t|{\"y\":1,\"z\":\"p\"}|(1,p)|(1,p)\n2|t|t|f|||none",
    ),
    (
        "SELECT a.x FROM a LEFT JOIN b ON b.y = a.x WHERE b IS NULL ORDER BY 1",
        "2",
    ),
    (
        "SELECT array_agg(b ORDER BY a.x) FROM a LEFT JOIN b ON b.y = a.x",
        "{\"(1,p)\",NULL}",
    ),
    (
        "SELECT a.x, b FROM b RIGHT JOIN a ON b.y = a.x ORDER BY 1",
        "1|(1,p)\n2|",
    ),
    (
        "SELECT count(b), count(a) FROM a FULL JOIN b ON b.y = a.x",
        "2|2",
    ),
    (
        "SELECT count(s) FROM a LEFT JOIN (SELECT 1 AS k) s ON a.x = 9",
        "0",
    ),
    (
        "SELECT b.y, (b).z FROM a LEFT JOIN b ON b.y = a.x ORDER BY a.x",
        "1|p\n|",
    ),
    (
        "SELECT count(b) FILTER (WHERE b IS NOT NULL) FROM a LEFT JOIN b ON true",
        "2",
    ),
    (
        "SELECT ROW(NULL, NULL) IS NULL, ROW(1, NULL) IS NULL, ROW(NULL, NULL) IS NOT NULL",
        "t|f|f",
    ),
    (
        "SELECT b IS NULL, b IS NOT NULL FROM b ORDER BY y",
        "f|t\nt|f",
    ),
    ("SELECT count(b) FROM b", "2"),
    (
        "SELECT a.x, b.* IS NULL FROM a LEFT JOIN b ON b.y = a.x ORDER BY 1",
        "1|f\n2|t",
    ),
    (
        "SELECT a.x, count(b), array_agg(b) FROM a LEFT JOIN b ON b.y = a.x GROUP BY a.x ORDER BY 1",
        "1|1|{\"(1,p)\"}\n2|0|{NULL}",
    ),
    (
        "SELECT a.x, c.k FROM a LEFT JOIN b ON b.y = a.x LEFT JOIN (VALUES (1), (2)) c(k) ON b IS NULL AND c.k > a.x - 1 ORDER BY 1, 2",
        "1|\n2|2",
    ),
    (
        "SELECT a.x, (SELECT count(*) FROM b b2 WHERE b IS NULL) FROM a LEFT JOIN b ON b.y = a.x ORDER BY 1",
        "1|0\n2|2",
    ),
    (
        "SELECT a.x FROM a LEFT JOIN b ON b.y = a.x WHERE b IS NULL AND (SELECT true) ORDER BY 1",
        "2",
    ),
    (
        "SELECT count(*) FILTER (WHERE b IS NULL), count(*) FILTER (WHERE b IS NULL AND (SELECT true)) FROM a LEFT JOIN b ON b.y = a.x",
        "1|1",
    ),
    (
        "SELECT a.x, count(*) FILTER (WHERE b IS NULL AND (SELECT true)), count(b) FROM a LEFT JOIN b ON b.y = a.x GROUP BY a.x ORDER BY 1",
        "1|0|1\n2|1|0",
    ),
    (
        "SELECT a.x, c.k FROM a LEFT JOIN b ON b.y = a.x LEFT JOIN (VALUES (1), (2)) c(k) ON b IS NULL AND c.k > (SELECT a.x - 1) ORDER BY 1, 2",
        "1|\n2|2",
    ),
    (
        "SELECT a.x, c.k FROM a LEFT JOIN b ON b.y = a.x JOIN (VALUES (1), (2)) c(k) ON c.k = a.x AND (b IS NULL OR (SELECT false)) ORDER BY 1, 2",
        "2|2",
    ),
];
