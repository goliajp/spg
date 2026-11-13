//! A domain's default as PostgreSQL 18.6 gives it: a call is made at each
//! insert (`nextval` numbers the rows, where the table could not even be
//! made), a column's own default wins, `ALTER DOMAIN … SET DEFAULT`
//! reaches the columns without one, and the default reads back in PG's
//! form. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_domain_default_is_taken_at_each_insert() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create sequence sq",
        "create domain dn as int default nextval('sq')",
        "create domain dc as int default 7",
        "create table u (id int, a dn, b dn default 100, c dc)",
        "insert into u (id) values (1), (2)",
    ] {
        ok(&mut s, sql);
    }
    let rows =
        "select string_agg(a::text || '/' || b::text || '/' || c::text, ',' order by id) from u";
    assert_eq!(one(&mut s, rows), "1/100/7,2/100/7");
    assert_eq!(
        one(
            &mut s,
            "select count(*) from pg_attrdef where adrelid = 'u'::regclass"
        ),
        "1"
    );
    let shown = "select string_agg(domain_name || '=' || domain_default, ',' order by domain_name) \
                 from information_schema.domains where domain_name in ('dn', 'dc')";
    assert_eq!(one(&mut s, shown), "dc=7,dn=nextval('sq'::regclass)");
    ok(&mut s, "alter domain dc set default 9");
    ok(&mut s, "insert into u (id) values (3)");
    ok(&mut s, "alter domain dc drop default");
    ok(&mut s, "insert into u (id) values (4)");
    let c = "select string_agg(coalesce(c::text, 'n'), ',' order by id) from u";
    assert_eq!(one(&mut s, c), "7,7,9,n");
}

/// A column's own default, a call or a constant, outlives the domain's.
#[test]
fn a_columns_own_default_wins_over_its_domains() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create sequence sq",
        "create domain dn as int default nextval('sq')",
        "create domain dc as int default 7",
        "create table u2 (id int, e dn default (random() * 0 + 42)::int, f dc default 100)",
        "insert into u2 (id) values (1)",
        "alter domain dc set default 9",
        "insert into u2 (id) values (2)",
    ] {
        ok(&mut s, sql);
    }
    let rows = "select string_agg(e::text || '/' || f::text, ',' order by id) from u2";
    assert_eq!(one(&mut s, rows), "42/100,42/100");
}
