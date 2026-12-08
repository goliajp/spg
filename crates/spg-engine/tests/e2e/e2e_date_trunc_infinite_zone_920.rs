//! 9.2.0 — `date_trunc(unit, timestamptz, zone)` keeps an infinity.
//!
//! PostgreSQL 18.6 answers `infinity` and `-infinity` whatever the zone; SPG shifted the
//! infinity by the zone's offset, refusing it east of Greenwich and truncating a finite
//! instant west of it. An unknown zone is refused by name first, as PostgreSQL does. Every
//! expected answer is PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

fn zoned() -> Engine {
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

#[test]
fn an_infinity_truncated_in_a_zone_stays_infinite() {
    let mut e = zoned();
    for session in ["UTC", "Asia/Tokyo", "America/New_York"] {
        assert_eq!(run(&mut e, &format!("SET TIME ZONE '{session}'")), "");
        for zone in ["Asia/Tokyo", "America/New_York", "+05", "-05", "UTC"] {
            for unit in [
                "microseconds",
                "second",
                "hour",
                "day",
                "week",
                "month",
                "millennium",
            ] {
                let sql = format!(
                    "SELECT date_trunc('{unit}', 'infinity'::timestamptz, '{zone}'), \
                     date_trunc('{unit}', '-infinity'::timestamptz, '{zone}')"
                );
                assert_eq!(run(&mut e, &sql), "infinity|-infinity", "{session}: {sql}");
            }
        }
    }
    for sql in [
        "SELECT date_trunc('day', 'infinity'::timestamptz, 'Nowhere/Zone')",
        "SELECT date_trunc('day', '2024-01-01'::timestamptz, 'Nowhere/Zone')",
        "SELECT '2024-01-01'::timestamptz AT TIME ZONE 'Nowhere/Zone'",
        "SELECT make_timestamptz(2020, 1, 1, 0, 0, 0, 'Nowhere/Zone')",
    ] {
        assert_eq!(
            run(&mut e, sql),
            "ERROR:  22023: time zone \"Nowhere/Zone\" not recognized",
            "{sql}"
        );
    }
    // an unknown unit is refused for an infinity as for a finite instant
    let finite = run(
        &mut e,
        "SELECT date_trunc('bogus', '2024-01-01'::timestamptz, 'Asia/Tokyo')",
    );
    assert!(finite.starts_with("ERROR:  "), "{finite}");
    assert_eq!(
        run(
            &mut e,
            "SELECT date_trunc('bogus', 'infinity'::timestamptz, 'Asia/Tokyo')"
        ),
        finite
    );
}
