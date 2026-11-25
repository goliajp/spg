//! 9.2.0 — a view's column has the collation its expression derives, as
//! PostgreSQL 18.6 reports it in `pg_attribute.attcollation` and
//! information_schema, and compares and sorts by it: a column's own, an
//! expression's over a collated column, a COLLATE's, a domain's, else the
//! default for a collatable type. Expected values are PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_view_column_has_the_collation_it_derives() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "create table cc (a text collate \"POSIX\", b text collate \"C\", n int, t text, v varchar(5))",
                "",
            ),
            ("create domain dc as text collate \"C\"", ""),
            (
                "create view vv as select a, b, n, t, v, b || '' as x, upper(a) as y, t collate \"C\" as z, 'lit'::text as w, 'q' as u, 'x'::dc as d, n::text as nt from cc",
                "",
            ),
            (
                "select attname, collname, attcollation from pg_attribute a left join pg_collation c on c.oid = a.attcollation where attrelid = 'vv'::regclass and attnum > 0 order by attnum",
                "a|POSIX|951\nb|C|950\nn|NULL|0\nt|default|100\nv|default|100\nx|C|950\ny|POSIX|951\nz|C|950\nw|default|100\nu|default|100\nd|C|950\nnt|default|100",
            ),
            (
                "create materialized view mv as select a, b || '' as x, t from cc",
                "",
            ),
            (
                "select attname, collname from pg_attribute a left join pg_collation c on c.oid = a.attcollation where attrelid = 'mv'::regclass and attnum > 0 order by attnum",
                "a|POSIX\nx|C\nt|default",
            ),
            (
                "select column_name, collation_name from information_schema.columns where table_name = 'vv' order by ordinal_position",
                "a|POSIX\nb|C\nn|NULL\nt|NULL\nv|NULL\nx|C\ny|POSIX\nz|C\nw|NULL\nu|NULL\nd|C\nnt|NULL",
            ),
            ("create collation mc from \"C\"", ""),
            ("create table cm (m text collate mc)", ""),
            ("create view vm as select m, m || '' as m2 from cm", ""),
            (
                "select attname, collname from pg_attribute a left join pg_collation c on c.oid = a.attcollation where attrelid = 'vm'::regclass and attnum > 0 order by attnum",
                "m|mc\nm2|mc",
            ),
        ],
    );
}

#[test]
fn a_view_column_compares_by_its_collation() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create table cc (a text collate \"en_US\", t text)", ""),
            ("insert into cc values ('a', 'a'), ('B', 'B')", ""),
            (
                "create view vv as select a, t, a || '' as x, t collate \"en_US\" as z from cc",
                "",
            ),
            (
                "select string_agg(a, ',' order by a), string_agg(x, ',' order by x), string_agg(z, ',' order by z) from vv",
                "a,B|a,B|a,B",
            ),
            ("select a from vv order by a", "a\nB"),
            ("select x from vv where x < 'b' order by x", "a"),
        ],
    );
}
