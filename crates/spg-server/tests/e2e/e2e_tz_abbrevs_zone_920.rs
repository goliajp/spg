//! 9.2.0 — `pg_timezone_abbrevs_zone()` and `pg_timezone_abbrevs_abbrevs()`,
//! the halves of pg_timezone_abbrevs (the abbreviations the session zone has
//! used, and the default list), which SPG refused as missing functions. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn the_session_zone_lists_its_abbreviations() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "SET timezone = 'Asia/Tokyo'");
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(abbrev || '|' || utc_offset || '|' || is_dst, ',' ORDER BY abbrev) \
             FROM pg_timezone_abbrevs_zone()"
        ),
        "JDT|10:00:00|true,JST|09:00:00|false,LMT|09:18:59|false"
    );
    // the default list's half, under the same session
    assert_eq!(
        one(&mut s, "SELECT count(*) FROM pg_timezone_abbrevs_abbrevs()"),
        "195"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
