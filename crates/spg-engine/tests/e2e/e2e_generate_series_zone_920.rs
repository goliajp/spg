//! 9.2.0 — `generate_series(timestamptz, timestamptz, interval, text)`
//! steps the calendar part of its interval on the clock of the zone it
//! names, as PostgreSQL 18.6 does, so a daily series keeps local midnight
//! across a DST change; in FROM and in a target list alike, refusing a zone
//! it does not know with 22023. SPG took no fourth argument. Expected
//! values are PostgreSQL's, under a UTC session.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_series_steps_on_the_clock_of_the_zone_it_names() {
    let mut e = Engine::new();
    assert_eq!(run(&mut e, "SET timezone = 'UTC'"), "");
    for (sql, want) in [
        (
            "SELECT string_agg(g::text, ',') FROM generate_series('2026-03-28 00:00+00'::timestamptz, \
             '2026-03-30 00:00+00', '1 day', 'Europe/Paris') g",
            "2026-03-28 00:00:00+00,2026-03-29 00:00:00+00,2026-03-29 23:00:00+00",
        ),
        (
            "SELECT string_agg(g::text, ',') FROM generate_series('2026-10-24 22:00+00'::timestamptz, \
             '2026-10-27 00:00+00', '1 day', 'Europe/Paris') g",
            "2026-10-24 22:00:00+00,2026-10-25 23:00:00+00,2026-10-26 23:00:00+00",
        ),
        (
            "SELECT string_agg(g::text, ',') FROM generate_series('2026-01-31 00:00+00'::timestamptz, \
             '2026-04-30 00:00+00', '1 month', 'Asia/Tokyo') g",
            "2026-01-31 00:00:00+00,2026-02-28 00:00:00+00,2026-03-28 00:00:00+00,2026-04-28 00:00:00+00",
        ),
        (
            "SELECT string_agg(g::text, ',') FROM (SELECT generate_series('2026-03-28 00:00+00'::timestamptz, \
             '2026-03-29 12:00+00', '12 hours', 'Europe/Paris') g) s",
            "2026-03-28 00:00:00+00,2026-03-28 12:00:00+00,2026-03-29 00:00:00+00,2026-03-29 12:00:00+00",
        ),
        (
            "SELECT pg_typeof(g) FROM generate_series('2026-03-28'::date, '2026-03-29'::date, '1 day', 'UTC') g LIMIT 1",
            "timestamp with time zone",
        ),
        (
            "SELECT pg_typeof(g) FROM generate_series('2026-03-28 00:00'::timestamp, '2026-03-29 00:00'::timestamp, '1 day', 'UTC') g LIMIT 1",
            "timestamp with time zone",
        ),
        (
            "SELECT count(*) FROM pg_proc WHERE proname = 'generate_series' AND pronargs = 4",
            "1",
        ),
        (
            "SELECT count(*) FROM generate_series('2026-03-28 00:00+00'::timestamptz, '2026-03-30 00:00+00', '1 day', NULL)",
            "0",
        ),
        (
            "SELECT * FROM generate_series('2026-03-28 00:00+00'::timestamptz, '2026-03-30 00:00+00', '1 day', 'Nowhere/X')",
            "ERROR:  22023: time zone \"Nowhere/X\" not recognized",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
