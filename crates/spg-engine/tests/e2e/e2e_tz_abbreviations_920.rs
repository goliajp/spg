//! 9.2.0 — a time-zone abbreviation in a datetime reads as PostgreSQL 18.6
//! reads it: the session zone's own designations first, then the `Default`
//! set, where an abbreviation tied to a zone means what that zone's rules
//! said at the date (and, when the zone's data no longer names it, the
//! zone's offset then). SPG knew some twenty fixed abbreviations; `NZDT`,
//! `ACSST`, a session zone's `JDT` or `LMT` were syntax errors, and `SET
//! TIME ZONE 'JST'` was taken where PG refuses it; a timetz AT TIME ZONE
//! 'JST' moved the wrong way. `pg_timezone_abbrevs`
//! lists the same set. Every expected value is PostgreSQL 18.6's.

use spg_engine::{Engine, QueryResult};

fn engine() -> Engine {
    let mut e = Engine::new();
    e.set_tz_fns(
        spg_tzif::tz_offset_at,
        spg_tzif::tz_local_to_utc,
        spg_tzif::tz_canonical,
        spg_tzif::tz_abbrev_at,
    );
    e.set_tz_abbrev_fns(spg_tzif::tz_abbrev_meaning, spg_tzif::tz_zone_abbrevs);
    e
}

fn row(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}")) {
        QueryResult::Rows { rows, .. } => rows[0]
            .values
            .iter()
            .map(spg_engine::eval::value_to_text)
            .collect::<Vec<_>>()
            .join("|"),
        other => panic!("{sql}: {other:?}"),
    }
}

#[test]
fn abbreviations_read_as_postgres_reads_them() {
    let mut e = engine();
    // a host without tzdata cannot say what a zone-tied abbreviation means
    if spg_tzif::tz_canonical("Europe/Moscow").is_none() {
        return;
    }
    for (sql, want) in [
        (
            "SELECT '2026-01-01 12:00 NZDT'::timestamptz = '2025-12-31 23:00:00+00', \
             '2026-01-01 12:00 ACSST'::timestamptz = '2026-01-01 01:30:00+00', \
             '2026-01-01 12:00 EST'::timestamptz = '2026-01-01 17:00:00+00', \
             '2026-01-01 12:00 IST'::timestamptz = '2026-01-01 10:00:00+00'",
            "true|true|true|true",
        ),
        (
            "SELECT '2012-06-01 12:00 MSK'::timestamptz = '2012-06-01 08:00:00+00', \
             '2000-07-01 12:00 MSK'::timestamptz = '2000-07-01 09:00:00+00', \
             '1990-01-01 12:00 ART'::timestamptz = '1990-01-01 14:00:00+00', \
             '2026-07-01 12:00 CLT'::timestamptz = '2026-07-01 16:00:00+00'",
            "true|true|true|true",
        ),
        (
            "SELECT ('2026-07-01 12:00'::timestamp AT TIME ZONE 'CET') = '2026-07-01 11:00:00+00', \
             ('2012-06-01 12:00'::timestamp AT TIME ZONE 'MSK') = '2012-06-01 08:00:00+00'",
            "true|true",
        ),
        // a timetz moves by the abbreviation's offset, east positive; 9.1.0
        // turned JST into -09
        (
            "SELECT '12:00+00'::timetz AT TIME ZONE 'JST', '12:00+00'::timetz AT TIME ZONE 'EST', \
             '12:00+00'::timetz AT TIME ZONE 'NZDT'",
            "21:00:00+09|07:00:00-05|01:00:00+13",
        ),
        ("SELECT count(*) FROM pg_timezone_abbrevs", "195"),
        (
            "SELECT utc_offset, is_dst FROM pg_timezone_abbrevs WHERE abbrev = 'IST'",
            "02:00:00|false",
        ),
        ("SHOW timezone_abbreviations", "Default"),
        (
            "SELECT boot_val, reset_val FROM pg_settings WHERE name = 'timezone_abbreviations'",
            "|Default",
        ),
    ] {
        assert_eq!(row(&mut e, sql), want, "{sql}");
    }
    // refused where the host's tzdata has no zone of the name, as on PG's
    // Debian image; Ubuntu's and macOS's still carry a `CET` zone
    for zone in ["JST", "CET"]
        .into_iter()
        .filter(|z| spg_tzif::tz_canonical(z).is_none())
    {
        let err = e
            .execute(&format!("SET timezone = '{zone}'"))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains(&format!(
                "invalid value for parameter \"TimeZone\": \"{zone}\""
            )),
            "{err}"
        );
    }
    // the session zone's designations come first, and add to the view
    e.execute("SET timezone = 'Asia/Tokyo'").unwrap();
    assert_eq!(
        row(
            &mut e,
            "SELECT '2026-01-01 12:00 JDT'::timestamptz = '2026-01-01 02:00:00+00', \
             '2026-01-01 12:00 LMT'::timestamptz = '2026-01-01 02:41:01+00'"
        ),
        "true|true"
    );
    assert_eq!(
        row(&mut e, "SELECT count(*) FROM pg_timezone_abbrevs"),
        "197"
    );
    e.execute("SET timezone = 'Asia/Kolkata'").unwrap();
    assert_eq!(
        row(
            &mut e,
            "SELECT '2026-01-01 12:00 IST'::timestamptz = '2026-01-01 06:30:00+00'"
        ),
        "true"
    );
    assert_eq!(
        row(
            &mut e,
            "SELECT utc_offset, is_dst FROM pg_timezone_abbrevs WHERE abbrev = 'IST'"
        ),
        "05:30:00|false"
    );
    e.execute("SET timezone = 'America/New_York'").unwrap();
    assert_eq!(
        row(&mut e, "SELECT count(*) FROM pg_timezone_abbrevs"),
        "198"
    );
}

/// An INSERT or UPDATE of a reading that ends in a zone name or an
/// abbreviation stores the instant it names, as a cast does; every such
/// INSERT was a syntax error (`for type timestamp`), 9.1.0's too.
#[test]
fn an_assignment_reads_the_zone_its_text_names() {
    let mut e = engine();
    if spg_tzif::tz_canonical("Asia/Tokyo").is_none() {
        return;
    }
    for sql in [
        "CREATE TABLE tzu (id int, t timestamptz)",
        "SET timezone = 'America/New_York'",
        "INSERT INTO tzu VALUES (1, '2026-01-01 12:00 Asia/Tokyo'), (2, '2026-01-01 12:00 JST'), \
         (3, '2026-01-01 12:00 EST'), (4, '2026-01-01 12:00')",
        "INSERT INTO tzu SELECT 5, '2026-01-01 12:00 NZDT'",
        "UPDATE tzu SET t = '2026-07-01 12:00 CEST' WHERE id = 4",
        "SET timezone = 'UTC'",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    let QueryResult::Rows { rows, .. } = e
        .execute("SELECT id, t AT TIME ZONE 'UTC' FROM tzu ORDER BY id")
        .unwrap()
    else {
        panic!("no rows");
    };
    let got: Vec<String> = rows
        .iter()
        .map(|r| {
            r.values
                .iter()
                .map(spg_engine::eval::value_to_text)
                .collect::<Vec<_>>()
                .join("|")
        })
        .collect();
    assert_eq!(
        got,
        [
            "1|2026-01-01 03:00:00",
            "2|2026-01-01 03:00:00",
            "3|2026-01-01 17:00:00",
            "4|2026-07-01 10:00:00",
            "5|2025-12-31 23:00:00",
        ]
    );
    for (sql, want) in [
        (
            "INSERT INTO tzu VALUES (6, '2026-01-01 12:00 Bogus/Zone')",
            "time zone \"bogus/zone\" not recognized",
        ),
        (
            "INSERT INTO tzu VALUES (7, '2026-01-01 12:00 XYZ')",
            "invalid input syntax for type timestamp with time zone: \"2026-01-01 12:00 XYZ\"",
        ),
        (
            "SELECT '2026-01-01 12:00 Bogus/Zone'::timestamptz",
            "time zone \"bogus/zone\" not recognized",
        ),
    ] {
        let err = e.execute(sql).unwrap_err();
        let (_, msg) = spg_engine::sqlstate::error_to_wire(&err);
        assert_eq!(msg, want, "{sql}");
    }
}

/// `timezone(abbr, x)` called as a function reads the abbreviation the
/// way AT TIME ZONE does (9.1.0 had JST's sign reversed and knew no NZDT);
/// an abbreviation the session zone had not used yet at that date takes
/// its first later meaning; an offset with seconds shows them.
#[test]
fn timezone_called_as_a_function_and_old_dates() {
    let mut e = engine();
    if spg_tzif::tz_canonical("Asia/Tokyo").is_none() {
        return;
    }
    let one = |e: &mut Engine, sql: &str| {
        let QueryResult::Rows { rows, .. } = e.execute(sql).unwrap() else {
            panic!("{sql}: no rows");
        };
        spg_engine::eval::value_to_text(&rows[0].values[0])
    };
    for (sql, want) in [
        (
            "SELECT timezone('JST', '2024-01-15 10:30:00+00'::timestamptz)",
            "2024-01-15 19:30:00",
        ),
        (
            "SELECT timezone('NZDT', '2024-01-15 10:30:00+00'::timestamptz)",
            "2024-01-15 23:30:00",
        ),
        (
            "SELECT timezone('JST', '2024-01-15 10:30:00'::timestamp) AT TIME ZONE 'UTC'",
            "2024-01-15 01:30:00",
        ),
    ] {
        assert_eq!(one(&mut e, sql), want, "{sql}");
    }
    e.execute("SET timezone = 'Asia/Tokyo'").unwrap();
    assert_eq!(
        one(&mut e, "SELECT '1900-01-01 12:00 JDT'::timestamptz::text"),
        "1900-01-01 11:00:00+09"
    );
    e.execute("SET timezone = 'Europe/Moscow'").unwrap();
    assert_eq!(
        one(&mut e, "SELECT '1900-01-01 12:00 MSK'::timestamptz::text"),
        "1900-01-01 11:30:17+02:30:17"
    );
    e.execute("SET timezone = 'UTC'").unwrap();
    e.execute("CREATE TABLE tz13 (t timestamptz)").unwrap();
    let err = e
        .execute("INSERT INTO tz13 VALUES ('294277-01-01 00:00')")
        .unwrap_err();
    let (_, msg) = spg_engine::sqlstate::error_to_wire(&err);
    assert_eq!(msg, "timestamp out of range: \"294277-01-01 00:00\"");
}
