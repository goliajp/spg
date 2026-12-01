//! 9.2.0 — a NUMERIC wider than 38 digits takes every value that fits its
//! precision and refuses one that does not, as PostgreSQL 18.6 does. SPG
//! checked such a value as if it had no decimals: `1.5::numeric(39,30)` and
//! inserting 1.5 into a DECIMAL(40,30) column failed with numeric field
//! overflow. A value it had to widen past 128 bits was not checked at all,
//! so 12345678901.5 was stored in a NUMERIC(40,30), which allows ten integer
//! digits. Every expected value is from live PG.

use spg_engine::{Engine, QueryResult};

fn text(e: &mut Engine, sql: &str) -> String {
    match e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"))
    {
        QueryResult::Rows { rows, .. } => match &rows[0].values[0] {
            spg_storage::Value::Text(s) => s.to_string(),
            other => panic!("{sql}: expected Text, got {other:?}"),
        },
        other => panic!("{sql}: expected Rows, got {other:?}"),
    }
}

fn overflow(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Err(err) => {
            let err = format!("{err}");
            assert!(err.contains("numeric field overflow"), "{sql}: {err}");
            err
        }
        Ok(r) => panic!("{sql}: expected numeric field overflow, got {r:?}"),
    }
}

#[test]
fn a_wide_numeric_takes_what_fits() {
    let mut e = Engine::new();
    for (sql, want) in [
        (
            "select (1.5::numeric(39,30))::text",
            "1.500000000000000000000000000000",
        ),
        (
            "select (9999999999.5::numeric(40,30))::text",
            "9999999999.500000000000000000000000000000",
        ),
        (
            "select (-9999999999.123456789::numeric(40,30))::text",
            "-9999999999.123456789000000000000000000000",
        ),
        ("select (12345::numeric(39,-2))::text", "12300"),
        (
            "select (1.5::numeric(60,50))::text",
            "1.50000000000000000000000000000000000000000000000000",
        ),
    ] {
        assert_eq!(text(&mut e, sql), want, "{sql}");
    }
    e.execute("create table nz (f numeric(40,30))").unwrap();
    e.execute("insert into nz values (1.5)").unwrap();
    assert_eq!(
        text(&mut e, "select f::text from nz"),
        "1.500000000000000000000000000000"
    );
}

#[test]
fn a_wide_numeric_refuses_what_does_not() {
    let mut e = Engine::new();
    overflow(&mut e, "select 99999999999::numeric(40,30)");
    overflow(&mut e, "select 12345678901.5::numeric(40,30)");
    overflow(&mut e, "select 12345678901.5::numeric(60,50)");
    e.execute("create table nz (f numeric(40,30))").unwrap();
    let err = overflow(&mut e, "insert into nz values (12345678901.5)");
    assert!(err.contains("less than 10^10"), "{err}");
}
