//! 9.2.0 — `today`, `tomorrow`, `yesterday` and `now` read the session's
//! calendar and clock, wherever they are written. SPG took the day from
//! UTC, so in a zone far from it `'today'` was another day; it refused
//! them as a column default, in INSERT and UPDATE values, after a time of
//! day and in `time`, `timetz` and `timestamp(n)`; and a default written
//! with one is read once, when it is given, as PostgreSQL stores it.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn relative_dates_read_the_session_calendar() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for zone in ["Pacific/Kiritimati", "Etc/GMT+12"] {
        ok(&mut s, &format!("SET TIME ZONE '{zone}'"));
        assert_eq!(
            one(
                &mut s,
                &format!(
                    "SELECT 'today'::date = (now() AT TIME ZONE '{zone}')::date, \
                     'today'::timestamptz = date_trunc('day', now()), \
                     'tomorrow'::timestamp = date_trunc('day', localtimestamp) + interval '1 day', \
                     'yesterday'::date = current_date - 1, 'now'::date = current_date, \
                     'today 10:00'::timestamp = date_trunc('day', localtimestamp) + interval '10 hours', \
                     'today'::timestamp(0) = date_trunc('day', localtimestamp), \
                     ' Today '::date = current_date, 'now'::time IS NOT NULL"
                )
            ),
            "t|t|t|t|t|t|t|t|t",
            "{zone}"
        );
    }
    ok(&mut s, "SET TIME ZONE 'Pacific/Kiritimati'");
    assert_eq!(one(&mut s, "SELECT 'now'::timetz::text ~ '\\+14$'"), "t");
    ok(
        &mut s,
        "CREATE TABLE rd (k int, d date DEFAULT 'today', t timestamptz DEFAULT 'now', \
         u timestamptz)",
    );
    ok(&mut s, "INSERT INTO rd (k, u) VALUES (1, 'today')");
    assert_eq!(
        one(
            &mut s,
            "SELECT d = current_date, t <= now(), u = date_trunc('day', now()), \
             u::text ~ ' 00:00:00\\+14$' FROM rd"
        ),
        "t|t|t|t"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg((column_default ~ '^''20[0-9: .+-]+''::')::text, ',' ORDER BY ordinal_position) \
             FROM information_schema.columns WHERE table_name = 'rd' AND column_name IN ('d', 't')"
        ),
        "true,true"
    );
    ok(&mut s, "UPDATE rd SET d = 'tomorrow', u = 'tomorrow 10:00'");
    assert_eq!(
        one(
            &mut s,
            "SELECT d = current_date + 1, \
             u = date_trunc('day', now()) + interval '1 day 10 hours' FROM rd"
        ),
        "t|t"
    );
    ok(
        &mut s,
        "ALTER TABLE rd ALTER COLUMN d SET DEFAULT 'yesterday'",
    );
    ok(&mut s, "ALTER TABLE rd ADD COLUMN e date DEFAULT 'today'");
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg((column_default ~ '^''20[0-9-]+''::date$')::text, ',' ORDER BY ordinal_position) \
             FROM information_schema.columns WHERE table_name = 'rd' AND column_name IN ('d', 'e')"
        ),
        "true,true"
    );
    ok(&mut s, "INSERT INTO rd (k) VALUES (2)");
    assert_eq!(
        one(
            &mut s,
            "SELECT d = current_date - 1, e = current_date FROM rd WHERE k = 2"
        ),
        "t|t"
    );
    ok(&mut s, "INSERT INTO rd (k, u) VALUES (3, 'now')");
    // what was written is what a restart reads back, `now` included
    let kept = one(
        &mut s,
        "SELECT string_agg(coalesce(d::text, '') || u::text, ',' ORDER BY k) FROM rd",
    );
    let mut child = across_restarts(&dir, child, |s| {
        ok(s, "SET TIME ZONE 'Pacific/Kiritimati'");
        assert_eq!(
            one(
                s,
                "SELECT string_agg(coalesce(d::text, '') || u::text, ',' ORDER BY k) FROM rd"
            ),
            kept
        );
    });
    let _ = child.kill();
    let _ = child.wait();
}
