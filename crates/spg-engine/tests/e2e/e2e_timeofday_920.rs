//! 9.2.0 — `timeofday()` is the wall clock now, in the session zone and
//! with its abbreviation, as PostgreSQL 18.6 prints it. It answered
//! `Wed Jan 01 00:00:00.000000 2020 UTC` at every call. The expected
//! strings are PG's `to_char(<the same instant>, 'Dy Mon DD
//! HH24:MI:SS.US YYYY TZ')`, which spells it the same way.

use spg_engine::{Engine, QueryResult};

fn october() -> i64 {
    1_792_288_666_060_584
}

fn march() -> i64 {
    1_772_751_845_000_007
}

fn engine(clock: spg_engine::ClockFn) -> Engine {
    let mut e = Engine::new().with_clock(clock);
    e.set_tz_fns(
        spg_tzif::tz_offset_at,
        spg_tzif::tz_local_to_utc,
        spg_tzif::tz_canonical,
        spg_tzif::tz_abbrev_at,
    );
    e
}

fn timeofday(e: &mut Engine) -> String {
    let QueryResult::Rows { rows, .. } = e.execute("SELECT timeofday()").unwrap() else {
        panic!("no rows");
    };
    spg_engine::eval::value_to_text(&rows[0].values[0])
}

#[test]
fn timeofday_reads_the_clock_in_the_session_zone() {
    if spg_tzif::tz_canonical("Asia/Tokyo").is_none() {
        return;
    }
    let mut e = engine(october);
    assert_eq!(timeofday(&mut e), "Sun Oct 18 01:57:46.060584 2026 UTC");
    for (zone, want) in [
        ("Asia/Tokyo", "Sun Oct 18 10:57:46.060584 2026 JST"),
        ("America/New_York", "Sat Oct 17 21:57:46.060584 2026 EDT"),
    ] {
        e.execute(&format!("SET timezone = '{zone}'")).unwrap();
        assert_eq!(timeofday(&mut e), want, "{zone}");
    }
    let mut e = engine(march);
    e.execute("SET timezone = 'GMT'").unwrap();
    assert_eq!(timeofday(&mut e), "Thu Mar 05 23:04:05.000007 2026 GMT");
}
