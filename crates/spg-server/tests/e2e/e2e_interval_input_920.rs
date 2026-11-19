//! Two inputs PostgreSQL 18.6 reads differently: `pg_catalog.interval`
//! names the type (SPG refused it as a syntax error, as `interval` is a
//! keyword), and a `Y-M` interval whose month is past 11 is 22015 interval
//! field value out of range (SPG read `'1-13'` as two years one month), as
//! is a literal's (`interval '1-12' year to month`), with the cursor at the
//! literal.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn interval_input_reads_as_postgresql_reads_it() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    assert_eq!(
        ok(
            &mut s,
            "select '5'::pg_catalog.interval, cast('1 day' as pg_catalog.interval), \
             '1-11'::interval, '-1-11'::interval"
        ),
        ["00:00:05|1 day|1 year 11 mons|-1 years -11 mons"]
    );
    // another schema's `interval` is a type of that schema, which there is none of
    let msgs = query(&mut s, "select '5'::public.interval");
    let e = msgs.iter().find(|m| m.ty == b'E').expect("public.interval");
    assert_eq!(
        field(&e.body, b'M').as_deref(),
        Some("type \"public.interval\" does not exist")
    );
    ok(&mut s, "create table yt (i interval)");
    for (sql, code, literal, value) in [
        ("select '1-13'::interval", "22015", "'1-13'", "1-13"),
        (
            "insert into yt values ('-2-12')",
            "22015",
            "'-2-12'",
            "-2-12",
        ),
        (
            "select interval '1-12' year to month",
            "22015",
            "'1-12'",
            "1-12",
        ),
        ("select interval 'abc'", "22007", "'abc'", "abc"),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some(code), "{sql}");
        let what = if code == "22015" {
            "interval field value out of range"
        } else {
            "invalid input syntax for type interval"
        };
        assert_eq!(
            field(&e.body, b'M'),
            Some(format!("{what}: \"{value}\"")),
            "{sql}"
        );
        let at = sql.find(literal).unwrap() + 1;
        assert_eq!(field(&e.body, b'P'), Some(at.to_string()), "{sql}");
    }
}
