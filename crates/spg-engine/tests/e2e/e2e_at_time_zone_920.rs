//! 9.2.0 — `x AT TIME ZONE zone` and `timezone(zone, x)` read every input
//! as PostgreSQL 18.6 does. A timestamptz with a numeric zone moved the
//! wrong way (`'+09'` is POSIX's, west of Greenwich), as did a timestamp
//! with an interval zone; a date or an untyped literal is an instant, which
//! SPG read as a wall clock or refused; a time takes the session zone's
//! offset first; a text has no overload. A view shows the call in the
//! syntax it was written in. Every expected value is PostgreSQL 18.6's,
//! in an `Asia/Tokyo` session.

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
    e.execute("SET timezone = 'Asia/Tokyo'").unwrap();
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

fn refusal(e: &mut Engine, sql: &str) -> String {
    let err = e.execute(sql).unwrap_err();
    spg_engine::sqlstate::error_to_wire(&err).1
}

#[test]
fn every_input_reads_as_postgres_reads_it() {
    let mut e = engine();
    if spg_tzif::tz_canonical("Asia/Tokyo").is_none() {
        return;
    }
    for (sql, want) in [
        (
            "SELECT ('2024-01-15 10:30:00+00'::timestamptz AT TIME ZONE '+09')::text, \
             ('2024-01-15 10:30:00'::timestamp AT TIME ZONE INTERVAL '2 hours')::text, \
             ('2024-01-15 10:30:00+00'::timestamptz AT TIME ZONE '-05:30')::text, \
             ('2024-01-15 10:30'::timestamp AT TIME ZONE '5')::text",
            "2024-01-15 01:30:00|2024-01-15 17:30:00+09|2024-01-15 16:00:00|2024-01-16 00:30:00+09",
        ),
        (
            "SELECT ('2024-01-15'::date AT TIME ZONE 'UTC')::text, \
             ('2024-01-15'::date AT TIME ZONE 'America/New_York')::text, \
             timezone('JST', '2024-01-15 10:30:00+00')::text, \
             timezone(INTERVAL '-03:30', '2024-01-15 10:30:00+00')::text",
            "2024-01-14 15:00:00|2024-01-14 10:00:00|2024-01-15 19:30:00|2024-01-15 07:00:00",
        ),
        (
            "SELECT ('12:00:00+00'::timetz AT TIME ZONE '+09')::text, \
             ('12:00:00+00'::timetz AT TIME ZONE INTERVAL '2 hours')::text, \
             ('12:00:00'::time AT TIME ZONE '+09')::text, \
             ('12:00:00'::time AT TIME ZONE 'UTC')::text",
            "03:00:00-09|14:00:00+02|18:00:00-09|03:00:00+00",
        ),
        (
            "SELECT (NULL::timestamptz AT TIME ZONE 'JST') IS NULL, \
             ('infinity'::timestamptz AT TIME ZONE 'JST')::text, \
             ('-infinity'::timestamp AT TIME ZONE '+03')::text, \
             timezone(NULL::text, '2024-01-15 10:30:00+00'::timestamptz) IS NULL",
            "true|infinity|-infinity|true",
        ),
        // a wall clock in a named zone across its DST changes
        (
            "SELECT ('2026-03-08 02:30'::timestamp AT TIME ZONE 'America/New_York')::text, \
             ('2026-11-01 01:30'::timestamp AT TIME ZONE 'America/New_York')::text",
            "2026-03-08 16:30:00+09|2026-11-01 15:30:00+09",
        ),
        (
            "SELECT pg_typeof('2024-01-15'::date AT TIME ZONE 'JST')::text, \
             pg_typeof('2024-01-15' AT TIME ZONE 'JST')::text, \
             pg_typeof('2024-01-15'::timestamp AT TIME ZONE 'JST')::text",
            "timestamp without time zone|timestamp without time zone|timestamp with time zone",
        ),
    ] {
        assert_eq!(row(&mut e, sql), want, "{sql}");
    }
    e.execute("CREATE TABLE tzv (t timestamptz, d date, x text)")
        .unwrap();
    e.execute("INSERT INTO tzv VALUES ('2024-01-15 10:30:00+00', '2024-01-15', 'a')")
        .unwrap();
    for (sql, want) in [
        (
            "SELECT timezone('JST', '2024-01-15 10:30:00+00'::text)",
            "function timezone(unknown, text) does not exist",
        ),
        (
            "SELECT x AT TIME ZONE INTERVAL '2 hours' FROM tzv",
            "function pg_catalog.timezone(interval, text) does not exist",
        ),
        (
            "SELECT ('2024-01-15'::date AT TIME ZONE INTERVAL '1 day')",
            "interval time zone \"1 day\" must not include months or days",
        ),
    ] {
        let got = refusal(&mut e, sql);
        assert_eq!(got.lines().next().unwrap(), want, "{sql}");
    }
}

/// AT TIME ZONE is the catalog's `timezone`, which a function of that name
/// on the path does not take over.
#[test]
fn at_time_zone_is_the_catalog_function() {
    let mut e = engine();
    e.execute(
        "CREATE FUNCTION public.timezone(text, timestamptz) RETURNS text LANGUAGE sql \
         AS $$ SELECT 'mine' $$",
    )
    .unwrap();
    assert_eq!(
        row(
            &mut e,
            "SELECT ('2024-01-15 10:30:00+00'::timestamptz AT TIME ZONE 'JST')::text, \
             timezone('JST'::text, '2024-01-15 10:30:00+00'::timestamptz)::text"
        ),
        "2024-01-15 19:30:00|2024-01-15 19:30:00"
    );
    // a closer user signature takes the written call, never AT TIME ZONE
    e.execute("DROP FUNCTION public.timezone(text, timestamptz)")
        .unwrap();
    e.execute(
        "CREATE FUNCTION public.timezone(varchar, timestamptz) RETURNS text LANGUAGE sql \
         AS $$ SELECT 'mine' $$",
    )
    .unwrap();
    assert_eq!(
        row(
            &mut e,
            "SELECT timezone('JST'::varchar, '2024-01-15 10:30:00+00'::timestamptz)::text, \
             ('2024-01-15 10:30:00+00'::timestamptz AT TIME ZONE 'JST'::varchar)::text"
        ),
        "mine|2024-01-15 19:30:00"
    );
}

/// A view shows AT TIME ZONE in its own syntax and a written call as one;
/// a timestamp or interval constant meeting its type is its normal form,
/// where SPG had written `::text` against a timestamp.
#[test]
fn definitions_show_the_syntax_written() {
    let mut e = engine();
    e.execute("CREATE TABLE tzv (t timestamptz, d date, x text)")
        .unwrap();
    e.execute(
        "CREATE VIEW tzvw AS SELECT ((t + interval '1 hour') AT TIME ZONE 'JST') AS a, \
         pg_catalog.timezone('JST', t) AS b, (t AT TIME ZONE 'UTC') = '2024-01-15 10:30' AS c \
         FROM tzv WHERE (t AT TIME ZONE 'JST') > '2024-01-01'",
    )
    .unwrap();
    let def = row(&mut e, "SELECT pg_get_viewdef('tzvw'::regclass, false)");
    for want in [
        "AT TIME ZONE 'JST'::text) AS a,",
        "    timezone('JST'::text, t) AS b,",
        "    ((t AT TIME ZONE 'UTC'::text) = '2024-01-15 10:30:00'::timestamp without time zone) AS c",
        "  WHERE ((t AT TIME ZONE 'JST'::text) > '2024-01-01 00:00:00'::timestamp without time zone);",
    ] {
        assert!(def.contains(want), "{want}\n{def}");
    }
    e.execute(
        "CREATE TABLE ti (i interval CHECK (i > interval '1 hour'), \
         n timestamp CHECK (n >= '2024-01-01'), s text CHECK ('a' = 'a'))",
    )
    .unwrap();
    assert_eq!(
        row(
            &mut e,
            "SELECT string_agg(pg_get_constraintdef(oid), ' / ' ORDER BY conname) \
             FROM pg_constraint WHERE conrelid = 'ti'::regclass"
        ),
        "CHECK (('a'::text = 'a'::text)) / CHECK ((i > '01:00:00'::interval)) / \
         CHECK ((n >= '2024-01-01 00:00:00'::timestamp without time zone))"
    );
    // an untyped literal on the left, inside COALESCE, an interval spelled
    // another way
    e.execute(
        "CREATE TABLE tc (i interval CHECK (i < '48 hours'), \
         n timestamp CHECK ('2024-01-01' <= n), \
         m timestamp CHECK (COALESCE(m, '2024-01-01') > '2023-06-01'))",
    )
    .unwrap();
    assert_eq!(
        row(
            &mut e,
            "SELECT string_agg(pg_get_constraintdef(oid), ' / ' ORDER BY conname) \
             FROM pg_constraint WHERE conrelid = 'tc'::regclass"
        ),
        "CHECK ((i < '48:00:00'::interval)) / \
         CHECK ((COALESCE(m, '2024-01-01 00:00:00'::timestamp without time zone) > \
         '2023-06-01 00:00:00'::timestamp without time zone)) / \
         CHECK (('2024-01-01 00:00:00'::timestamp without time zone <= n))"
    );
}
