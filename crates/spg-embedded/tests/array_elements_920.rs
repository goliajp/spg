//! 9.2.0 — the elements of an integer array's text, read as the scalar
//! reads them: PostgreSQL 18.6 takes `'{"1"," 2 "}'::int[]`, `{0x10,1_000}`
//! and a padded element, and reports an element past the type's range as
//! out of range. SPG split the text on commas and refused all three, in a
//! cast and in a column alike. Answers and messages are PostgreSQL 18.6's.

use spg_embedded::Database;
use spg_storage::Value;

#[test]
fn an_integer_array_reads_its_elements_as_the_scalar_does() {
    let mut db = Database::open_in_memory();
    let mut wrong = Vec::new();
    for (sql, want) in [
        ("select '{\"1\",\" 2 \"}'::int[]::text", "{1,2}"),
        ("select '{\"1\"}'::bigint[]::text", "{1}"),
        ("select '{ 1 , 2 }'::int[]::text", "{1,2}"),
        (
            "select '{0x10,1_000,+3, -4 }'::int[]::text",
            "{16,1000,3,-4}",
        ),
        ("select '{0x10}'::bigint[]::text", "{16}"),
        (
            "select '{{\"1\",2},{3,\"4\"}}'::int[]::text",
            "{{1,2},{3,4}}",
        ),
        (
            "select '{\"NULL\"}'::int[]",
            "ERR:invalid input syntax for type integer: \"NULL\"",
        ),
        (
            "select '{\"\"}'::int[]",
            "ERR:invalid input syntax for type integer: \"\"",
        ),
        (
            "select '{3000000000}'::int[]",
            "ERR:value \"3000000000\" is out of range for type integer",
        ),
        (
            "select '{x}'::int[]",
            "ERR:invalid input syntax for type integer: \"x\"",
        ),
        (
            "select '{9223372036854775808}'::bigint[]",
            "ERR:value \"9223372036854775808\" is out of range for type bigint",
        ),
    ] {
        let got = match db.query(sql) {
            Ok(r) => match &r[0][0] {
                Value::Text(s) => s.to_string(),
                other => format!("{other:?}"),
            },
            Err(e) => format!("ERR:{e}"),
        };
        let hit = match want.strip_prefix("ERR:") {
            Some(msg) => got.starts_with("ERR:") && got.contains(msg),
            None => got == want,
        };
        if !hit {
            wrong.push(format!("{sql}: {got}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    // a column takes the same text
    db.execute("CREATE TABLE qt (a int[], b bigint[], c smallint[])")
        .unwrap();
    db.execute("INSERT INTO qt VALUES ('{\"1\",\" 2 \",NULL}', '{\"3\"}', '{\"4\"}')")
        .unwrap();
    let got = db
        .query("SELECT a::text || '|' || b::text || '|' || c::text FROM qt")
        .unwrap();
    assert_eq!(got[0][0], Value::text("{1,2,NULL}|{3}|{4}"));
    let err = db
        .execute("INSERT INTO qt (a) VALUES ('{3000000000}')")
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("value \"3000000000\" is out of range for type integer"),
        "{err}"
    );
}
