//! 9.2.0 — a stored value survives being written back as SQL text.
//!
//! The write-ahead log records a prepared write as its bind-final SQL: the
//! parameters rendered to literals (`substitute_placeholders`), replayed
//! after a crash by parsing that text again. From 9.2.0 a transaction's
//! net write-set is logged the same way. So every value a column can hold
//! must come back from its literal exactly — the same bits, not an equal
//! looking value — whatever session setting rendered it and whatever
//! setting replays it.
//!
//! For each type and each edge value: store it, read it back, then write
//! it to a second table two ways — with the value as a bound parameter
//! (what the live server does) and as the rendered text parsed again under
//! another time zone (what recovery does). The two must hold the same.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

const CASES: &[(&str, &[&str])] = &[
    ("smallint", &["-32768", "32767", "0"]),
    ("int", &["-2147483648", "2147483647"]),
    ("bigint", &["-9223372036854775808", "9223372036854775807"]),
    (
        "real",
        &[
            "0.1",
            "'NaN'",
            "'Infinity'",
            "'-Infinity'",
            "'-0'",
            "1.4e-45",
            "3.4028235e38",
        ],
    ),
    (
        "double precision",
        &[
            "0.1",
            "0.1 + 0.2",
            "'NaN'",
            "'Infinity'",
            "'-0'",
            "5e-324",
            "1.7976931348623157e308",
            "1.0000000000000002",
        ],
    ),
    (
        "numeric",
        &[
            "0.1",
            "-123456789012345678901234567890.123456789",
            "1e-30",
            "'NaN'",
            "100.00",
            "-0.0",
        ],
    ),
    ("numeric(12,4)", &["1.5", "-99999999.9999"]),
    (
        "text",
        &[
            "''",
            "'it''s'",
            "'back\\slash'",
            "E'line\\nbreak\\ttab'",
            "'unicode é 中文 😀'",
            "'$$dollar$$'",
        ],
    ),
    ("varchar(5)", &["'abc'", "'abcde'"]),
    ("char(4)", &["'ab'", "'abcd'"]),
    (
        "bytea",
        &["'\\x00ff10'::bytea", "''::bytea", "'\\x5c27'::bytea"],
    ),
    ("boolean", &["true", "false"]),
    (
        "date",
        &[
            "'2024-02-29'",
            "'0001-01-01'",
            "'infinity'",
            "'-infinity'",
            "'4713-01-01 BC'",
        ],
    ),
    ("time", &["'00:00:00'", "'23:59:59.999999'"]),
    ("timetz", &["'12:34:56.789+05:30'", "'00:00:00-12'"]),
    (
        "timestamp",
        &[
            "'2024-01-01 12:34:56.123456'",
            "'infinity'",
            "'0044-03-15 12:00 BC'",
        ],
    ),
    (
        "timestamptz",
        &[
            "'2024-01-01 12:34:56.123456+00'",
            "'2024-06-30 23:59:59.999999-07'",
            "'infinity'",
            "'-infinity'",
        ],
    ),
    (
        "interval",
        &[
            "'1 year 2 months 3 days 04:05:06.789'",
            "'-1 day 00:00:01'",
            "'0'",
        ],
    ),
    ("uuid", &["'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11'"]),
    (
        "json",
        &[
            "'{\"b\":1, \"a\":[1,2.50,\"x\"]}'",
            "'\"\\u00e9\"'",
            "'1e400'",
        ],
    ),
    (
        "jsonb",
        &[
            "'{\"b\":1, \"a\":[1,2.50,\"x\"]}'",
            "'{\"k\":\"q\\\"uote\"}'",
            "'123456789012345678901234567890'",
            "'null'",
        ],
    ),
    ("int[]", &["'{1,NULL,-3}'", "'{}'", "'{{1,2},{3,4}}'"]),
    ("text[]", &["ARRAY['a,b', 'c\"d', NULL, '', 'NULL']"]),
    ("inet", &["'192.168.1.5/24'", "'::1'"]),
    ("cidr", &["'10.0.0.0/8'"]),
    ("macaddr", &["'08:00:2b:01:02:03'"]),
    ("int4range", &["'[1,10)'", "'empty'", "'(,5]'"]),
    ("tstzrange", &["'[2024-01-01 00:00+00,infinity)'"]),
    ("bit(4)", &["B'1010'"]),
    ("varbit", &["B'10110'"]),
    ("tsvector", &["'fat cat''s mat'"]),
];

fn one(e: &mut Engine, sql: &str) -> Value<'static> {
    match e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x:?}")) {
        QueryResult::Rows { rows, .. } => rows[0].values[0].clone(),
        other => panic!("{sql}: {other:?}"),
    }
}

#[test]
fn every_value_survives_its_literal() {
    let mut failures = Vec::new();
    let mut refused: Vec<String> = Vec::new();
    let mut checked = 0;
    for (ty, values) in CASES {
        for lit in *values {
            let mut e = Engine::new();
            e.execute("SET TimeZone = 'Asia/Kolkata'").unwrap();
            e.execute(&format!("CREATE TABLE src (v {ty})"))
                .unwrap_or_else(|x| panic!("{ty}: {x:?}"));
            e.execute(&format!("CREATE TABLE live (v {ty})")).unwrap();
            e.execute(&format!("CREATE TABLE replay (v {ty})")).unwrap();
            if let Err(x) = e.execute(&format!("INSERT INTO src VALUES ({lit})")) {
                refused.push(format!("{ty} {lit}: {x:?}"));
                continue;
            }
            let stored = one(&mut e, "SELECT v FROM src");
            let insert = e.prepare("INSERT INTO live VALUES ($1)").unwrap();
            let bound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                e.execute_prepared(insert, std::slice::from_ref(&stored))
            }));
            match bound {
                Ok(Ok(_)) => {}
                Ok(Err(x)) => {
                    checked += 1;
                    failures.push(format!("{ty} {lit}\n    bound insert failed: {x:?}"));
                    continue;
                }
                Err(_) => {
                    checked += 1;
                    failures.push(format!("{ty} {lit}\n    bound insert panicked"));
                    continue;
                }
            }
            let mut rendered = e.prepare("INSERT INTO replay VALUES ($1)").unwrap();
            let param = stored.clone();
            let render = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                spg_engine::substitute_placeholders(&mut rendered, &[param])
            }));
            match render {
                Ok(Ok(())) => {}
                Ok(Err(x)) => {
                    checked += 1;
                    failures.push(format!("{ty} {lit}\n    render failed: {x:?}"));
                    continue;
                }
                Err(_) => {
                    checked += 1;
                    failures.push(format!("{ty} {lit}\n    render panicked"));
                    continue;
                }
            }
            let text = rendered.to_string();
            e.execute("SET TimeZone = 'UTC'").unwrap();
            let replayed = e.execute(&text);
            let live = one(&mut e, "SELECT v FROM live");
            let back = match replayed {
                Ok(_) => format!("{:?}", one(&mut e, "SELECT v FROM replay")),
                Err(x) => format!("replay failed: {x:?}"),
            };
            checked += 1;
            if format!("{live:?}") != back || format!("{stored:?}") != format!("{live:?}") {
                failures.push(format!(
                    "{ty} {lit}\n    stored {stored:?}\n    live   {live:?}\n    replay {back}\n    via    {text}"
                ));
            }
        }
    }
    // Values SPG cannot store yet, by name: a change here (support landing,
    // or a new refusal) is news either way.
    let refused_names: Vec<&str> = refused
        .iter()
        .map(|r| r.split_once(':').map_or(r.as_str(), |(n, _)| n))
        .collect();
    assert!(refused_names.is_empty(), "{refused:#?}");
    assert!(checked >= 80, "the matrix ran: {checked}");
    assert!(
        failures.is_empty(),
        "{} of {checked}:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// An infinite bound of a tstzrange has no zone. SPG wrote `infinity+00`,
/// which PostgreSQL 18 never writes (measured:
/// `["2024-01-01 00:00:00+00",infinity)`) and which SPG's own input then
/// overflowed on.
#[test]
fn an_infinite_range_bound_is_written_as_postgresql_writes_it() {
    let mut e = Engine::new();
    let text = |e: &mut Engine, sql: &str| spg_engine::eval::value_to_text(&one(e, sql));
    assert_eq!(
        text(
            &mut e,
            "SELECT '[2024-01-01 00:00+00,infinity)'::tstzrange::text"
        ),
        "[\"2024-01-01 00:00:00+00\",infinity)"
    );
    assert_eq!(
        text(
            &mut e,
            "SELECT '[-infinity,2024-01-01 00:00+00)'::tstzrange::text"
        ),
        "[-infinity,\"2024-01-01 00:00:00+00\")"
    );
    assert!(
        e.execute("SELECT '[infinity+00,)'::tstzrange").is_err(),
        "not a panic"
    );
}

/// A string bound beside a timestamp, to a place whose type nothing infers,
/// stays untyped: `jcol #> $1` reads it as text[], as PostgreSQL 18.6 does,
/// not as the text the inference falls back to.
#[test]
fn a_string_bound_where_no_type_is_inferred_stays_untyped() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE j (jcol jsonb, ts timestamp)")
        .unwrap();
    e.execute("INSERT INTO j VALUES ('{\"a\": 1}', '2020-01-01')")
        .unwrap();
    let sql = "SELECT count(*) FROM j WHERE jcol #> $1 IS NOT NULL AND ts < $2";
    let stmt = e.prepare(sql).unwrap();
    let params = [
        Value::Text("{a}".into()),
        Value::Timestamp(4_000_000_000_000_000),
    ];
    let QueryResult::Rows { rows, .. } = e.execute_prepared(stmt, &params).unwrap() else {
        panic!("{sql}: no rows");
    };
    assert_eq!(rows[0].values[0], Value::BigInt(1));
}
