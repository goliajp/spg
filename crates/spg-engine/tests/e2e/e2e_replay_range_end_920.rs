//! 9.2.0 — statements an earlier build committed replay to what that build stored.
//!
//! 9.2.0 refuses `CREATE DOMAIN d AS date DEFAULT 'nope'` and a session-zone shift past the
//! timestamp range; a log written by 9.1.0, or by a build before those refusals, holds such
//! statements as committed, and recovery must not stop on them. The values below are what
//! goliakk/spg:9.1.0 stored for the same statements, read back after a restart.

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

fn replay(e: &mut Engine, older: bool, sql: &str) -> String {
    e.replay_as_older_release(older);
    let out = spg_engine::replaying_committed(|| run(e, sql));
    e.replay_as_older_release(false);
    out
}

#[test]
fn a_logged_domain_default_the_base_type_refuses_replays() {
    for older in [false, true] {
        let mut e = Engine::new();
        let sql = "CREATE DOMAIN dd AS date DEFAULT 'nope'";
        assert_eq!(replay(&mut e, older, sql), "", "older={older}");
        assert_eq!(
            run(&mut e, "SELECT typname FROM pg_type WHERE typname = 'dd'"),
            "dd"
        );
        assert_eq!(
            run(&mut e, "CREATE DOMAIN de AS date DEFAULT 'nope'"),
            "ERROR:  22007: invalid input syntax for type date: \"nope\""
        );
    }
}

#[test]
fn a_shift_past_the_range_end_replays_to_the_value_910_stored() {
    let mut e = zoned();
    let edge = "'294247-01-10 04:00:54.775806+00'::timestamptz";
    let west = "'4714-11-24 00:00:01+00 BC'::timestamptz";
    let late = "'2024-01-01 20:00+00'::timestamptz";
    for sql in [
        "SET TIME ZONE 'Asia/Tokyo'".to_owned(),
        "CREATE TABLE r (id int, ts timestamp, d date)".to_owned(),
        format!("INSERT INTO r (id, ts) VALUES (1, {edge}::timestamp)"),
        format!("INSERT INTO r (id, ts) VALUES (2, {edge})"),
        format!("INSERT INTO r (id, d) VALUES (3, {edge})"),
        format!("INSERT INTO r (id, ts) SELECT 4, x::timestamp FROM (VALUES ({edge})) v(x)"),
        format!("INSERT INTO r (id, ts) SELECT 5, x FROM (VALUES ({edge})) v(x)"),
        format!("INSERT INTO r (id, d) SELECT 6, x::date FROM (VALUES ({edge})) v(x)"),
        "INSERT INTO r (id, ts) VALUES (7, 'infinity'::timestamptz)".to_owned(),
        "SET TIME ZONE 'America/New_York'".to_owned(),
        format!("INSERT INTO r (id, ts) VALUES (8, {west}::timestamp)"),
        format!("INSERT INTO r (id, ts) VALUES (9, {west})"),
        "INSERT INTO r (id, ts) VALUES (10, 'infinity'::timestamptz)".to_owned(),
        "INSERT INTO r (id, ts) VALUES (11, '-infinity'::timestamptz)".to_owned(),
        // 9.1.0 took a date column's day from the instant in UTC
        "SET TIME ZONE 'Asia/Tokyo'".to_owned(),
        format!("INSERT INTO r (id, d) VALUES (12, {late})"),
        format!("INSERT INTO r (id, ts) VALUES (13, {late})"),
        format!("INSERT INTO r (id, d) SELECT 14, x FROM (VALUES ({late})) v(x)"),
        format!("INSERT INTO r (id, d) SELECT 15, x::date FROM (VALUES ({late})) v(x)"),
        // and a cast of one in VALUES on UTC as well
        format!("INSERT INTO r (id, ts) VALUES (16, {late}::timestamp)"),
        format!("INSERT INTO r (id, d) VALUES (17, {late}::date)"),
        format!("INSERT INTO r (id, ts) SELECT 18, {late}::timestamp"),
        "SET TIME ZONE 'UTC'".to_owned(),
    ] {
        assert_eq!(replay(&mut e, true, &sql), "", "{sql}");
    }
    assert_eq!(
        run(&mut e, "SELECT id, ts, d FROM r ORDER BY id"),
        "1|294247-01-10 04:00:54.775806|\n\
         2|294247-01-10 04:00:54.775806|\n\
         3||294247-01-10\n\
         4|infinity|\n\
         5|294247-01-10 04:00:54.775806|\n\
         6||294247-01-10\n\
         7|infinity|\n\
         8|4714-11-24 00:00:01 BC|\n\
         9|4714-11-23 19:03:59 BC|\n\
         10|294247-01-09 23:00:54.775807|\n\
         11|-infinity|\n\
         12||2024-01-01\n\
         13|2024-01-02 05:00:00|\n\
         14||2024-01-01\n\
         15||2024-01-02\n\
         16|2024-01-01 20:00:00|\n\
         17||2024-01-01\n\
         18|2024-01-02 05:00:00|"
    );
}
