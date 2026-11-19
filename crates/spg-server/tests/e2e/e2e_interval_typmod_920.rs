//! `interval` takes its type modifier as PostgreSQL 18.6 does: the fields
//! it keeps (`HOUR TO MINUTE`, `YEAR`) and the precision of its seconds.
//! A value of one has the fields below its last cleared and its seconds
//! rounded, a bare literal given to one is read in its last field, and the
//! catalog, a table made from a query and a restart all keep the modifier.
//! SPG ignored it: `'…'::interval year` read `year` as a column alias, an
//! `interval(1)` column stored 1.26 seconds, and every column was
//! `interval`. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{across_restarts, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const CASTS: &[(&str, &str)] = &[
    (
        "select '5'::interval minute, '5'::interval, '1 2'::interval day to hour, \
         '1:30'::interval minute to second, '1:30'::interval",
        "00:05:00|00:00:05|1 day 02:00:00|00:01:30|01:30:00",
    ),
    (
        "select '1 year 2 mons 3 days 04:05:06.789'::interval year, \
         '1 year 2 mons 3 days 04:05:06.789'::interval month, \
         '1 year 2 mons 3 days 04:05:06.789'::interval day, \
         '1 year 2 mons 3 days 04:05:06.789'::interval hour",
        "1 year|1 year 2 mons|1 year 2 mons 3 days|1 year 2 mons 3 days 04:00:00",
    ),
    (
        "select '04:05:06.789'::interval second(1), '04:05:06.789'::interval day to second(0), \
         '-1.25 sec'::interval(1), interval '1.26' second(1)",
        "04:05:06.8|04:05:07|-00:00:01.3|00:00:01.3",
    ),
    (
        "select '1.5'::interval minute, '1.5'::interval year, '1-2'::interval year to month, \
         '7'::interval day to second, interval '90' minute",
        "00:01:00|1 year|1 year 2 mons|00:00:07|01:30:00",
    ),
    // only a bare literal is read in the last field; any other value is
    // an interval first
    (
        "select ('9'::text)::interval minute, (interval '90 sec')::interval minute, \
         cast('5' as interval minute)",
        "00:00:00|00:01:00|00:05:00",
    ),
    (
        "select format_type(1186, 2147418113), format_type(1186, 201392127), \
         format_type(1083, 4), format_type(1266, 2)",
        "interval(1)|interval hour to minute|time(4) without time zone|time(2) with time zone",
    ),
];

#[test]
fn a_qualified_interval_cast_keeps_its_fields() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for (sql, want) in CASTS {
        assert_eq!(ok(&mut s, sql), [*want], "{sql}");
    }
    // a view keeps the cast, and a constant in the value its fields leave
    ok(&mut s, "create table vt (b interval second(3))");
    ok(
        &mut s,
        "create view vv as select '5'::interval minute m, b::interval minute w from vt",
    );
    assert_eq!(
        ok(&mut s, "select pg_get_viewdef('vv')"),
        [" SELECT '00:05:00'::interval minute AS m,\n    (b)::interval minute AS w\n   FROM vt;"]
    );
}

#[test]
fn an_interval_column_keeps_its_modifier() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "create table it (a interval hour to minute, b interval second(3), c interval(2), \
         d interval year, t time(4))",
        "insert into it values ('5', '5.12345', '1.256', '7', '10:00:00.123456')",
        "insert into it values (interval '90 sec', '1 min 2.7777 sec'::interval, \
         '1 day 1.255 sec', '18 months', '10:00')",
        "create table al (x interval, y text)",
        "insert into al values ('1 day 02:03:04.5678', '9')",
        "alter table al alter column x type interval hour to minute",
        "alter table al alter column y type interval minute using y::interval minute",
        "create table x1 as select a, b, '5'::interval minute m from it",
        "create table x3 as select coalesce(a, a) c, case when d > '0' then a else a end e from it",
        "create table oc (k int primary key, a interval minute)",
        "insert into oc values (1, '5')",
        "insert into oc values (1, '7') on conflict (k) do update set a = '9'",
        "create table x2 (like it)",
        "create view v1 as select c, '1'::interval(1) n, '5'::interval minute m from it",
    ] {
        ok(&mut s, sql);
    }
    let types = |s: &mut std::net::TcpStream, rel: &str| {
        ok(
            s,
            &format!(
                "select string_agg(format_type(atttypid, atttypmod), ', ' order by attnum) \
                 from pg_attribute where attrelid = '{rel}'::regclass and attnum > 0"
            ),
        )
    };
    let child = across_restarts(&dir, child, |s| {
        assert_eq!(
            ok(s, "select * from it order by d"),
            [
                "00:01:00|00:01:02.778|1 day 00:00:01.26|1 year|10:00:00",
                "00:05:00|00:00:05.123|00:00:01.26|7 years|10:00:00.1235",
            ]
        );
        assert_eq!(ok(s, "select * from al"), ["1 day 02:03:00|00:00:00"]);
        assert_eq!(
            types(s, "it"),
            [
                "interval hour to minute, interval second(3), interval(2), interval year, \
              time(4) without time zone"
            ]
        );
        assert_eq!(types(s, "al"), ["interval hour to minute, interval minute"]);
        assert_eq!(
            types(s, "x1"),
            ["interval hour to minute, interval second(3), interval minute"]
        );
        assert_eq!(
            types(s, "x2"),
            [
                "interval hour to minute, interval second(3), interval(2), interval year, \
              time(4) without time zone"
            ]
        );
        assert_eq!(
            types(s, "v1"),
            ["interval(2), interval(1), interval minute"]
        );
        assert_eq!(
            types(s, "x3"),
            ["interval hour to minute, interval hour to minute"]
        );
        assert_eq!(ok(s, "select a from oc"), ["00:09:00"]);
        assert_eq!(
            ok(
                s,
                "select string_agg(atttypmod::text, ',' order by attnum) from pg_attribute \
                 where attrelid = 'it'::regclass and attnum between 1 and 4"
            ),
            ["201392127,268435459,2147418114,327679"]
        );
        assert_eq!(
            ok(
                s,
                "select column_name, interval_type, interval_precision, datetime_precision \
                 from information_schema.columns where table_name = 'it' and column_name < 't' \
                 order by ordinal_position"
            ),
            [
                "a|HOUR TO MINUTE|NULL|6",
                "b|SECOND(3)|NULL|3",
                "c|NULL|NULL|2",
                "d|YEAR|NULL|6"
            ]
        );
    });
    // a value written after the restart is held to the modifier too
    let mut s = crate::e2e_drop_column_920::reconnect(&dir);
    ok(&mut s, "update it set a = '7' where d = '7 years'");
    // an INSERT naming its columns reads them the same way
    ok(&mut s, "insert into it (a, d) values ('3', '2')");
    assert_eq!(
        ok(&mut s, "select a, d from it where d = '2 years'"),
        ["00:03:00|2 years"]
    );
    assert_eq!(
        ok(&mut s, "select a from it where d = '7 years'"),
        ["00:07:00"]
    );
    drop(crate::common::ChildGuard(child));
}
