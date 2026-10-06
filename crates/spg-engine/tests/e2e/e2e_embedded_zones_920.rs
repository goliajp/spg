//! 9.2.0 — an engine embedded without a server reads named time zones
//! from the system's zone database, as the server does. It took `SET TIME
//! ZONE 'Asia/Tokyo'` and then answered every clock in UTC, so a date
//! read or written at 05:00 in Tokyo was the previous day.

use spg_engine::{Engine, QueryResult, testkit};

/// 2025-06-15T20:00:00Z, which is 2025-06-16 05:00 in Tokyo.
const MICROS: i64 = 1_750_017_600_000_000;

fn one(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}")) {
        QueryResult::Rows { rows, .. } => spg_engine::eval::value_to_text(&rows[0].values[0]),
        other => panic!("{sql}: {other:?}"),
    }
}

#[test]
fn a_named_zone_is_read_without_a_server() {
    let cfg = testkit::EnvConfig::builder()
        .fixed_clock_micros(MICROS)
        .build();
    let mut e = Engine::new().with_env_cfg(cfg);
    for sql in [
        "SET TIME ZONE 'Asia/Tokyo'",
        "CREATE TABLE d (x date, y text)",
        "INSERT INTO d VALUES (now()::date, now()::text)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    assert_eq!(one(&mut e, "SELECT now()::text"), "2025-06-16 05:00:00+09");
    assert_eq!(
        one(&mut e, "SELECT x::text || ' ' || y FROM d"),
        "2025-06-16 2025-06-16 05:00:00+09"
    );
    assert_eq!(
        one(&mut e, "SELECT '2025-06-16 05:00:00'::timestamptz::text"),
        "2025-06-16 05:00:00+09"
    );
    e.execute("SET DateStyle = 'SQL, DMY'").unwrap();
    assert_eq!(
        one(&mut e, "SELECT TIMESTAMPTZ '2025-06-15 20:00:00+00'::text"),
        "16/06/2025 05:00:00 JST"
    );
    assert!(e.execute("SET TIME ZONE 'Nowhere/Fake'").is_err());
}
