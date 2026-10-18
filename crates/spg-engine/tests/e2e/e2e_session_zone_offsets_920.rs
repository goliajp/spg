//! 9.2.0 — a session zone given as a fixed offset reads as PostgreSQL 18.6
//! reads it. A string is POSIX's, west of Greenwich positive: `'+05:30'`
//! shows `05:00:00-05:30` where SPG showed `16:00:00+05:30`, every
//! timestamptz eleven hours off; `'XYZ+3'`, `'JST-9'`, `'<+05>-05'` name
//! their zone. A plain number and `INTERVAL '…'` are hours east, kept in
//! the bracketed form SHOW prints (`<+09>-09`), and an offset with seconds
//! is refused. `to_char`'s `TZ` is empty for an unnamed offset and `OF`
//! carries its minutes.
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
fn fixed_offset_session_zones_read_as_postgres_reads_them() {
    let mut e = Engine::new();
    for (sql, want) in CASES {
        let got = run(&mut e, sql);
        // a command PostgreSQL completed answers with its tag
        let tag = !want.is_empty() && want.chars().all(|c| c.is_ascii_uppercase() || c == ' ');
        if tag {
            assert!(!got.starts_with("ERROR"), "{sql}: {got}");
        } else {
            assert_eq!(&got, want, "{sql}");
        }
    }
}

const CASES: &[(&str, &str)] = &[
    ("SET TIME ZONE '+05:30'", "SET"),
    (
        "SELECT current_setting('TimeZone'), '2024-07-15 10:30:00+00'::timestamptz::text, to_char('2024-07-15 10:30:00+00'::timestamptz, 'HH24:MI TZ TZH:TZM OF'), '2024-07-15 10:30'::timestamptz AT TIME ZONE 'UTC'",
        "+05:30|2024-07-15 05:00:00-05:30|05:00  -05:30 -05:30|2024-07-15 16:00:00",
    ),
    ("SET TIME ZONE '-03'", "SET"),
    (
        "SELECT current_setting('TimeZone'), '2024-07-15 10:30:00+00'::timestamptz::text, to_char('2024-07-15 10:30:00+00'::timestamptz, 'HH24:MI TZ TZH:TZM OF')",
        "<-03>+03|2024-07-15 07:30:00-03|07:30 -03 -03:00 -03",
    ),
    ("SET TIME ZONE '+9'", "SET"),
    (
        "SELECT current_setting('TimeZone'), '2024-07-15 10:30:00+00'::timestamptz::text, to_char('2024-07-15 10:30:00+00'::timestamptz, 'HH24:MI TZ TZH:TZM OF')",
        "<+09>-09|2024-07-15 19:30:00+09|19:30 +09 +09:00 +09",
    ),
    ("SET TIME ZONE '-9:30'", "SET"),
    (
        "SELECT current_setting('TimeZone'), '2024-07-15 10:30:00+00'::timestamptz::text, to_char('2024-07-15 10:30:00+00'::timestamptz, 'HH24:MI TZ TZH:TZM OF')",
        "-9:30|2024-07-15 20:00:00+09:30|20:00  +09:30 +09:30",
    ),
    ("SET TIME ZONE 'XYZ+3'", "SET"),
    (
        "SELECT current_setting('TimeZone'), '2024-07-15 10:30:00+00'::timestamptz::text, to_char('2024-07-15 10:30:00+00'::timestamptz, 'HH24:MI TZ TZH:TZM OF'), '2024-07-15 10:30'::timestamptz AT TIME ZONE 'UTC'",
        "XYZ+3|2024-07-15 07:30:00-03|07:30 XYZ -03:00 -03|2024-07-15 13:30:00",
    ),
    ("SET TIME ZONE 'JST-9'", "SET"),
    (
        "SELECT current_setting('TimeZone'), '2024-07-15 10:30:00+00'::timestamptz::text, to_char('2024-07-15 10:30:00+00'::timestamptz, 'HH24:MI TZ TZH:TZM OF')",
        "JST-9|2024-07-15 19:30:00+09|19:30 JST +09:00 +09",
    ),
    ("SET TIME ZONE 'GMT+2'", "SET"),
    (
        "SELECT current_setting('TimeZone'), '2024-07-15 10:30:00+00'::timestamptz::text, '2024-07-15 10:30'::timestamptz AT TIME ZONE 'UTC'",
        "GMT+2|2024-07-15 08:30:00-02|2024-07-15 12:30:00",
    ),
    ("SET TIME ZONE '<+05>-05'", "SET"),
    (
        "SELECT current_setting('TimeZone'), '2024-07-15 10:30:00+00'::timestamptz::text, to_char('2024-07-15 10:30:00+00'::timestamptz, 'HH24:MI TZ TZH:TZM OF')",
        "<+05>-05|2024-07-15 15:30:00+05|15:30 +05 +05:00 +05",
    ),
    ("SET TIME ZONE 5.5", "SET"),
    (
        "SELECT current_setting('TimeZone'), '2024-07-15 10:30:00+00'::timestamptz::text, to_char('2024-07-15 10:30:00+00'::timestamptz, 'HH24:MI TZ TZH:TZM OF')",
        "<+05:30>-05:30|2024-07-15 16:00:00+05:30|16:00 +05:30 +05:30 +05:30",
    ),
    ("SET TIME ZONE INTERVAL '+05:30' HOUR TO MINUTE", "SET"),
    (
        "SELECT current_setting('TimeZone'), '2024-07-15 10:30:00+00'::timestamptz::text",
        "<+05:30>-05:30|2024-07-15 16:00:00+05:30",
    ),
    ("SET TIME ZONE INTERVAL '-08:00'", "SET"),
    (
        "SELECT current_setting('TimeZone'), '2024-07-15 10:30:00+00'::timestamptz::text, to_char('2024-07-15 10:30:00+00'::timestamptz, 'HH24:MI TZ TZH:TZM OF')",
        "<-08>+08|2024-07-15 02:30:00-08|02:30 -08 -08:00 -08",
    ),
    ("SET TIME ZONE 0", "SET"),
    ("SELECT current_setting('TimeZone')", "<+00>-00"),
    ("SET TIME ZONE '+05:30:00'", "SET"),
    ("SELECT current_setting('TimeZone')", "+05:30:00"),
    (
        "SET TIME ZONE 'XYZ+05:30:15'",
        "ERROR:  22023: time zone \"XYZ+05:30:15\" appears to use leap seconds\nDETAIL:  PostgreSQL does not support leap seconds.",
    ),
    (
        "SET TIME ZONE INTERVAL '1 day'",
        "ERROR:  22023: invalid value for parameter \"TimeZone\": \"INTERVAL '1 day'\"\nDETAIL:  Cannot specify days in time zone interval.",
    ),
    (
        "SET TIME ZONE 'nonsense+'",
        "ERROR:  22023: invalid value for parameter \"TimeZone\": \"nonsense+\"",
    ),
    ("SET TIME ZONE 'UTC+25'", "SET"),
    (
        "SELECT current_setting('TimeZone'), '2024-07-15 10:30:00+00'::timestamptz::text",
        "UTC+25|2024-07-14 09:30:00-25",
    ),
    ("SET TIME ZONE 'UTC'", "SET"),
    (
        "SELECT ('2024-07-15 10:30'::timestamp AT TIME ZONE '-05:30:15')::text, ('2024-07-15 10:30+00'::timestamptz AT TIME ZONE '+09')::text, ('2024-07-15 10:30'::timestamp AT TIME ZONE 'XYZ+3')::text",
        "2024-07-15 04:59:45+00|2024-07-15 01:30:00|2024-07-15 13:30:00+00",
    ),
    ("SET datestyle = 'Postgres'", "SET"),
    ("SET TIME ZONE 'JST-9'", "SET"),
    (
        "SELECT '2024-07-15 10:30:00+00'::timestamptz::text",
        "Mon Jul 15 19:30:00 2024 JST",
    ),
    ("SET TIME ZONE '+9'", "SET"),
    (
        "SELECT '2024-07-15 10:30:00+00'::timestamptz::text",
        "Mon Jul 15 19:30:00 2024 +09",
    ),
    ("SET TIME ZONE '+05:30'", "SET"),
    (
        "SELECT '2024-07-15 10:30:00+00'::timestamptz::text",
        "Mon Jul 15 05:00:00 2024 ",
    ),
    ("SET datestyle = 'SQL'", "SET"),
    ("SET TIME ZONE 'XYZ+3'", "SET"),
    (
        "SELECT '2024-07-15 10:30:00+00'::timestamptz::text",
        "07/15/2024 07:30:00 XYZ",
    ),
];
