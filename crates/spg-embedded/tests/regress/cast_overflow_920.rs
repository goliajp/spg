//! 9.2.0 — a float function that leaves the finite range, a negated
//! integer constant, and the input errors of dates and to_date, as
//! PostgreSQL 18.6 has them: `power(10, 400)`, `2 ^ 1024` and
//! `exp(1000)` answered Infinity where PostgreSQL raises "value out of
//! range: overflow"; `-2147483648` was a bigint, so `abs(-2147483648)`
//! answered 2147483648 where PostgreSQL raises "integer out of range".
//! Messages and values are PostgreSQL 18.6's.

use spg_embedded::Database;
use spg_storage::Value;

#[test]
fn values_and_errors_at_the_edges_of_the_numeric_types() {
    let mut db = Database::open_in_memory();
    let mut wrong = Vec::new();
    for (sql, want) in [
        (
            "SELECT power(10::float8, 400)",
            "Err:value out of range: overflow",
        ),
        ("SELECT 2 ^ 1024", "Err:value out of range: overflow"),
        (
            "SELECT exp(1000::float8)",
            "Err:value out of range: overflow",
        ),
        (
            "SELECT exp(-1000::float8)",
            "Err:value out of range: underflow",
        ),
        (
            "SELECT power(1e-200::float8, 2)",
            "Err:value out of range: underflow",
        ),
        ("SELECT exp('-infinity'::float8)::text", "0"),
        ("SELECT abs(-2147483648)", "Err:integer out of range"),
        ("SELECT -(-2147483648)::int", "Err:integer out of range"),
        ("SELECT -((-32768)::int2)", "Err:smallint out of range"),
        (
            "SELECT pg_typeof(-2147483648)::text || '|' || pg_typeof(-2147483649)::text || '|' || \
             (-2 ^ 2)::text || '|' || pg_typeof(-5)::text",
            "integer|bigint|4|integer",
        ),
        (
            "SELECT to_date('2024-02-31', 'YYYY-MM-DD')",
            "Err:date/time field value out of range: \"2024-02-31\"",
        ),
        (
            "SELECT to_date('xx-01-01', 'YYYY-MM-DD')",
            "Err:invalid value \"xx-0\" for \"YYYY\"",
        ),
        (
            "SELECT to_date('2024-x-01', 'YYYY-MM-DD')",
            "Err:invalid value \"x-\" for \"MM\"",
        ),
        (
            "SELECT to_timestamp('2024-01-01 aa', 'YYYY-MM-DD HH24')",
            "Err:invalid value \"aa\" for \"HH24\"",
        ),
    ] {
        let got = match db.query(sql) {
            Ok(r) => match &r[0][0] {
                Value::Text(s) => s.to_string(),
                other => format!("{other:?}"),
            },
            Err(e) => format!("Err:{e}"),
        };
        if !(got == want || (want.starts_with("Err:") && got.contains(&want[4..]))) {
            wrong.push(format!("{sql}: {got}"));
        }
    }
    // a day the month lacks gets no DateStyle hint; a month past 12 does
    let feb = db
        .query("SELECT '2024-02-30'::date")
        .unwrap_err()
        .to_string();
    assert!(!feb.contains("DateStyle"), "{feb}");
    let m13 = db
        .query("SELECT '2024-13-01'::date")
        .unwrap_err()
        .to_string();
    assert!(m13.contains("DateStyle"), "{m13}");
    assert!(wrong.is_empty(), "{wrong:#?}");
    db.execute("CREATE VIEW vneg AS SELECT -2147483648 AS a, -5 AS b, 2147483648 AS c")
        .unwrap();
    let def = db.query("SELECT pg_get_viewdef('vneg')").unwrap();
    assert_eq!(
        def[0][0],
        Value::text(
            " SELECT '-2147483648'::integer AS a,\n    '-5'::integer AS b,\n    \
             '2147483648'::bigint AS c;"
        )
    );
    // a sign binds tighter than `^`, on a column as on a constant
    db.execute("CREATE TABLE tq (x float8)").unwrap();
    db.execute("INSERT INTO tq VALUES (2)").unwrap();
    db.execute("CREATE VIEW vq AS SELECT -x ^ 2 AS n, +x ^ 3 AS p, -x * 2 AS m FROM tq")
        .unwrap();
    let got = db.query("SELECT (n, p, m)::text FROM vq").unwrap();
    assert_eq!(got[0][0], Value::text("(4,8,-4)"));
    let def = db.query("SELECT pg_get_viewdef('vq')").unwrap();
    let Value::Text(def) = &def[0][0] else {
        panic!("{def:?}")
    };
    assert!(
        def.contains("((- x) * (2)::double precision) AS m") && def.contains("(+ x)"),
        "{def}"
    );
    db.execute("CREATE TABLE td (a int DEFAULT -2147483648, b int DEFAULT -5)")
        .unwrap();
    let got = db
        .query(
            "SELECT string_agg(column_default, '|' ORDER BY ordinal_position) \
             FROM information_schema.columns WHERE table_name = 'td'",
        )
        .unwrap();
    assert_eq!(
        got[0][0],
        Value::text("'-2147483648'::integer|'-5'::integer")
    );
    // the same, read back under the empty search path pg_dump sets
    db.execute("CREATE TABLE tq2 (x float8, m numeric, a int)")
        .unwrap();
    db.execute("CREATE VIEW vq2 AS SELECT -x * 2 AS p, m * -1 AS q, a + -2147483648 AS s FROM tq2")
        .unwrap();
    db.execute("CREATE INDEX tq2_i ON tq2 ((a * -2147483648))")
        .unwrap();
    let body = " SELECT ((- x) * (2)::double precision) AS p,\n    \
                (m * ('-1'::integer)::numeric) AS q,\n    \
                (a + '-2147483648'::integer) AS s\n   FROM ";
    for (path, from) in [("public", "tq2;"), ("''", "public.tq2;")] {
        db.execute(&format!("SET search_path = {path}")).unwrap();
        let got = db
            .query("SELECT pg_get_viewdef('public.vq2'), indexdef FROM pg_indexes WHERE tablename = 'tq2'")
            .unwrap();
        assert_eq!(got[0][0], Value::text(format!("{body}{from}")), "{path}");
        assert_eq!(
            got[0][1],
            Value::text(
                "CREATE INDEX tq2_i ON public.tq2 USING btree (((a * '-2147483648'::integer)))"
            ),
            "{path}"
        );
    }
}
