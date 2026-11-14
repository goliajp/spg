//! A timestamptz or timetz constant in a default, a CHECK or a view is read
//! once, in the session that writes the definition, and shown in the zone
//! of whoever reads it later, as PostgreSQL 18.6 does. SPG read a default
//! again on every INSERT in the inserting session's zone (nine hours apart
//! between a Tokyo and a UTC session), kept the text of a CHECK or a view
//! as written, and read an offset-less timetz as `+00` whatever the zone.
//! Every expected value is from live PG.

use spg_engine::{Engine, QueryResult};

fn rows(e: &mut Engine, sql: &str) -> Vec<String> {
    match e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"))
    {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| match &r.values[0] {
                spg_storage::Value::Text(s) => s.to_string(),
                other => panic!("{sql}: expected Text, got {other:?}"),
            })
            .collect(),
        other => panic!("{sql}: expected Rows, got {other:?}"),
    }
}

fn run(e: &mut Engine, sql: &str) {
    e.execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
}

#[test]
fn an_offsetless_timetz_takes_the_session_offset() {
    let mut e = Engine::new();
    run(&mut e, "SET timezone = 'Asia/Tokyo'");
    run(&mut e, "CREATE TABLE ttz (a timetz)");
    run(&mut e, "INSERT INTO ttz VALUES ('3:4')");
    assert_eq!(rows(&mut e, "SELECT '3:4'::timetz::text"), ["03:04:00+09"]);
    assert_eq!(
        rows(&mut e, "SELECT '3:4+2'::timetz::text"),
        ["03:04:00+02"]
    );
    assert_eq!(rows(&mut e, "SELECT a::text FROM ttz"), ["03:04:00+09"]);
}

#[test]
fn a_default_is_read_in_the_session_that_sets_it() {
    let mut e = Engine::new();
    run(&mut e, "SET timezone = 'Asia/Tokyo'");
    run(
        &mut e,
        "CREATE TABLE dz (k int, x timestamptz DEFAULT '2020-05-05 05:05', \
         y timetz DEFAULT '3:4', w timestamp DEFAULT '2020-05-05 05:05'::timestamptz)",
    );
    run(&mut e, "INSERT INTO dz (k) VALUES (1)");
    run(&mut e, "SET timezone = 'UTC'");
    run(&mut e, "INSERT INTO dz (k) VALUES (2)");
    assert_eq!(
        rows(
            &mut e,
            "SELECT concat_ws('|', k, x, y, w) FROM dz ORDER BY k"
        ),
        [
            "1|2020-05-04 20:05:00+00|03:04:00+09|2020-05-05 05:05:00",
            "2|2020-05-04 20:05:00+00|03:04:00+09|2020-05-04 20:05:00",
        ]
    );
    let defaults = "SELECT pg_get_expr(adbin, adrelid) FROM pg_attrdef \
                    WHERE adrelid = 'dz'::regclass ORDER BY adnum";
    assert_eq!(
        rows(&mut e, defaults)[0],
        "'2020-05-04 20:05:00+00'::timestamp with time zone"
    );
    run(&mut e, "SET timezone = 'Asia/Tokyo'");
    assert_eq!(
        rows(&mut e, defaults)[0],
        "'2020-05-05 05:05:00+09'::timestamp with time zone"
    );
    run(
        &mut e,
        "ALTER TABLE dz ALTER COLUMN x SET DEFAULT '2021-01-01 00:00'",
    );
    run(&mut e, "SET timezone = 'UTC'");
    run(&mut e, "INSERT INTO dz (k) VALUES (3)");
    assert_eq!(
        rows(&mut e, "SELECT x::text FROM dz WHERE k = 3"),
        ["2020-12-31 15:00:00+00"]
    );
    // a row with no column list, written in another zone
    run(&mut e, "SET timezone = 'Asia/Tokyo'");
    run(&mut e, "INSERT INTO dz VALUES (4, DEFAULT)");
    run(&mut e, "INSERT INTO dz VALUES (5)");
    run(&mut e, "SET timezone = 'UTC'");
    assert_eq!(
        rows(&mut e, "SELECT x::text FROM dz WHERE k IN (4, 5)"),
        ["2020-12-31 15:00:00+00", "2020-12-31 15:00:00+00"]
    );
    run(&mut e, "UPDATE dz SET x = DEFAULT WHERE k = 2");
    assert_eq!(
        rows(&mut e, "SELECT x::text FROM dz WHERE k = 2"),
        ["2020-12-31 15:00:00+00"]
    );
}

#[test]
fn a_check_and_a_view_keep_the_instant_they_were_written_with() {
    let mut e = Engine::new();
    run(&mut e, "SET timezone = 'Asia/Tokyo'");
    run(
        &mut e,
        "CREATE TABLE vt (tz timestamptz CHECK (tz > '2020-01-01'), t time, tt timetz)",
    );
    run(
        &mut e,
        "CREATE VIEW v AS SELECT tz IN ('2020-01-01', '2021-06-01 12:00') AS e, \
         '2020-03-01 10:00+05'::timestamptz AS f, t = '1:2:3.5' AS g, tt = '1:2' AS h FROM vt",
    );
    let check =
        "SELECT pg_get_constraintdef(oid) FROM pg_constraint WHERE conrelid = 'vt'::regclass";
    assert_eq!(
        rows(&mut e, check),
        ["CHECK ((tz > '2020-01-01 00:00:00+09'::timestamp with time zone))"]
    );
    let view = rows(&mut e, "SELECT pg_get_viewdef('v'::regclass)")[0].clone();
    assert!(
        view.contains(
            "(tz = ANY (ARRAY['2020-01-01 00:00:00+09'::timestamp with time zone, \
             '2021-06-01 12:00:00+09'::timestamp with time zone])) AS e"
        ),
        "{view}"
    );
    assert!(
        view.contains("'2020-03-01 14:00:00+09'::timestamp with time zone AS f"),
        "{view}"
    );
    assert!(
        view.contains("(t = '01:02:03.5'::time without time zone) AS g"),
        "{view}"
    );
    assert!(
        view.contains("(tt = '01:02:00+09'::time with time zone) AS h"),
        "{view}"
    );
    run(
        &mut e,
        "ALTER TABLE vt ADD CONSTRAINT c2 CHECK (tz < '2030-01-01')",
    );
    run(&mut e, "SET timezone = 'UTC'");
    assert_eq!(
        rows(&mut e, &format!("{check} ORDER BY conname")),
        [
            "CHECK ((tz < '2029-12-31 15:00:00+00'::timestamp with time zone))",
            "CHECK ((tz > '2019-12-31 15:00:00+00'::timestamp with time zone))",
        ]
    );
    let view = rows(&mut e, "SELECT pg_get_viewdef('v'::regclass)")[0].clone();
    assert!(
        view.contains("'2020-03-01 05:00:00+00'::timestamp with time zone AS f"),
        "{view}"
    );
}
