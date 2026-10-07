//! 9.2.0 — a timestamptz written as text by `||`, `concat`, `concat_ws`
//! and `format` carries the session's offset, as `::text` does. SPG held
//! the instant without its type and wrote it as a UTC timestamp:
//! `'2024-01-01 00:00+00'::timestamptz || ''` in Asia/Tokyo read
//! `2024-01-01 00:00:00` where PostgreSQL reads `2024-01-01 09:00:00+09`.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_timestamptz_written_as_text_keeps_its_offset() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "SET TIME ZONE 'Asia/Tokyo'");
    ok(
        &mut s,
        "CREATE TABLE tt (a timestamptz, b timestamp, c date)",
    );
    ok(
        &mut s,
        "INSERT INTO tt VALUES ('2024-01-01 00:00+00', '2024-01-01 00:00', '2024-01-01')",
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT a || '|', '|' || a, concat(a, '|'), concat_ws(',', a, b, c, true), \
             format('%s/%s', a, b) FROM tt"
        ),
        "2024-01-01 09:00:00+09|||2024-01-01 09:00:00+09|2024-01-01 09:00:00+09||\
         2024-01-01 09:00:00+09,2024-01-01 00:00:00,2024-01-01,t|\
         2024-01-01 09:00:00+09/2024-01-01 00:00:00"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT now() || '' = now()::text, concat(now()) = now()::text"
        ),
        "t|t"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT b || '|', c || '|', concat(true, 1, 1.5) FROM tt"
        ),
        "2024-01-01 00:00:00||2024-01-01||t11.5"
    );
    ok(&mut s, "SET TIME ZONE 'America/New_York'");
    assert_eq!(
        one(
            &mut s,
            "SELECT '2024-07-01 12:00+00'::timestamptz || '|' || '2024-01-01 12:00+00'::timestamptz"
        ),
        "2024-07-01 08:00:00-04|2024-01-01 07:00:00-05"
    );
    ok(&mut s, "SET DateStyle = 'SQL, DMY'");
    assert_eq!(
        one(&mut s, "SELECT a || '|', concat(a) FROM tt"),
        "31/12/2023 19:00:00 EST||31/12/2023 19:00:00 EST"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT '2024-01-02'::date || '|', interval '1 day' || '|'"
        ),
        "02/01/2024||1 day|"
    );
    let _ = child.kill();
    let _ = child.wait();
}
