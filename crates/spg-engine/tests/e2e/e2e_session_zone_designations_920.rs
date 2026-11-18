//! A zone abbreviation is read as one of the session zone's own
//! designations first, `UTC` and `GMT` included: in a session on `UTC+3`
//! the zone's standard time is called UTC, three hours west, so a literal
//! ending in `UTC` and `AT TIME ZONE 'UTC'` both mean that. Every expected
//! value is PostgreSQL 18.6's.

use spg_engine::{Engine, QueryResult};

fn engine(zone: &str) -> Engine {
    let mut e = Engine::new();
    e.set_tz_fns(
        spg_tzif::tz_offset_at,
        spg_tzif::tz_local_to_utc,
        spg_tzif::tz_canonical,
        spg_tzif::tz_abbrev_at,
    );
    e.set_tz_abbrev_fns(spg_tzif::tz_abbrev_meaning, spg_tzif::tz_zone_abbrevs);
    e.execute(&format!("SET TIME ZONE '{zone}'")).unwrap();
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
fn utc_is_the_session_zones_own_name_first() {
    let mut e = engine("UTC+3");
    assert_eq!(
        row(
            &mut e,
            "select ('2024-07-15 13:30+00'::timestamptz at time zone 'UTC')::text, \
             '2024-07-15 10:30 UTC'::timestamptz::text, \
             ('2024-07-15 10:30'::timestamp at time zone 'UTC')::text"
        ),
        "2024-07-15 10:30:00|2024-07-15 10:30:00-03|2024-07-15 10:30:00-03"
    );
    e.execute("create table zq (t timestamptz, s text)")
        .unwrap();
    e.execute("insert into zq values ('2024-07-15 10:30 UTC', '2024-07-15 10:30 UTC')")
        .unwrap();
    assert_eq!(
        row(
            &mut e,
            "select t::text, s::timestamptz::text, timezone('UTC', t)::text, \
             (t at time zone 'utc')::text from zq"
        ),
        "2024-07-15 10:30:00-03|2024-07-15 10:30:00-03|2024-07-15 10:30:00|2024-07-15 10:30:00"
    );
}

#[test]
fn gmt_is_too_and_a_utc_session_is_unchanged() {
    let mut e = engine("GMT+3");
    assert_eq!(
        row(
            &mut e,
            "select ('2024-07-15 13:30+00'::timestamptz at time zone 'GMT')::text, \
             '2024-07-15 10:30 GMT'::timestamptz::text, \
             ('2024-07-15 13:30+00'::timestamptz at time zone 'UTC')::text"
        ),
        "2024-07-15 10:30:00|2024-07-15 10:30:00-03|2024-07-15 13:30:00"
    );
    let mut e = engine("UTC");
    assert_eq!(
        row(
            &mut e,
            "select '2024-07-15 10:30 UTC'::timestamptz::text, \
             ('2024-07-15 10:30+00'::timestamptz at time zone 'UTC')::text"
        ),
        "2024-07-15 10:30:00+00|2024-07-15 10:30:00"
    );
}
