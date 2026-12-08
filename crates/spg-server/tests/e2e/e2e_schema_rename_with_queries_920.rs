//! A view or a rule command whose WITH query, FROM subquery or UNION peer
//! calls a function in a schema renamed to a name that starts with the old
//! one (`s` to `"s.y"`) follows the rename once, as PostgreSQL 18.6 keeps
//! the call by OID. Each such name used to be rewritten once per walk that
//! reached it, so it became `"s.y.y".f()` and reading the view or firing the
//! rule failed with 3F000. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};
use std::net::TcpStream;

fn session(setup: &[&str]) -> (crate::common::ChildGuard, TcpStream) {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in setup {
        ok(&mut s, sql);
    }
    (crate::common::ChildGuard(child), s)
}

const SCHEMA: [&str; 3] = [
    "create schema s",
    "create function s.f() returns int language sql as 'select 1'",
    "create table s.t (a int)",
];

#[test]
fn views_read_after_the_schema_takes_a_longer_name() {
    let (_guard, mut s) = session(&SCHEMA);
    for sql in [
        "create table tx (a text)",
        "insert into tx values ('b'), ('A')",
        "create collation s.c from \"C\"",
        "create view v1 as with w as (select s.f() x) select x from w",
        "create view v2 as with a as (with b as (select s.f() x) select x from b) select x from a",
        "create view v3 as with a as (with b as (with c as (select s.f() x) select x from c) \
         select x from b) select x from a",
        "create view v4 as select x from (select s.f() x) q",
        "create view v5 as select 2 x union all select s.f()",
        "create view v6 as with w as (select a collate s.c as a from tx order by a collate s.c) \
         select a from w",
    ] {
        ok(&mut s, sql);
    }
    ok(&mut s, "alter schema s rename to \"s.y\"");
    for (sql, want) in [
        ("select x from v1", "1"),
        ("select x from v2", "1"),
        ("select x from v3", "1"),
        ("select x from v4", "1"),
        ("select string_agg(x::text, ',' order by x) from v5", "1,2"),
        ("select string_agg(a, ',') from v6", "A,b"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    for v in ["v1", "v2", "v3", "v4", "v5"] {
        let def = one(&mut s, &format!("select pg_get_viewdef('{v}')"));
        assert!(
            def.contains("\"s.y\".f()") && !def.contains("s.y.y"),
            "{v}: {def}"
        );
    }
    let def = one(&mut s, "select pg_get_viewdef('v6')");
    assert!(def.contains("\"s.y\".c") && !def.contains("s.y.y"), "{def}");
}

#[test]
fn a_rule_inserting_from_a_with_query_fires_after_the_rename() {
    let (_guard, mut s) = session(&SCHEMA);
    ok(&mut s, "create table lg (a int)");
    ok(
        &mut s,
        "create rule r as on insert to s.t do also \
         with w as (select s.f() x) insert into lg select x from w",
    );
    ok(&mut s, "alter schema s rename to \"s.y\"");
    ok(&mut s, "insert into \"s.y\".t values (1)");
    assert_eq!(one(&mut s, "select string_agg(a::text, ',') from lg"), "1");
}

#[test]
fn a_rule_updating_from_a_with_query_fires_after_the_rename() {
    let (_guard, mut s) = session(&SCHEMA);
    ok(&mut s, "create table lg (a int)");
    ok(&mut s, "insert into lg values (1)");
    ok(
        &mut s,
        "create rule r as on insert to s.t do also with w as (select s.f() + 10 x) \
         update lg set a = lg.a + w.x from w where lg.a = s.f()",
    );
    ok(&mut s, "alter schema s rename to \"s.y\"");
    ok(&mut s, "insert into \"s.y\".t values (1)");
    assert_eq!(one(&mut s, "select string_agg(a::text, ',') from lg"), "12");
}

#[test]
fn a_rule_deleting_using_a_with_query_fires_after_the_rename() {
    let (_guard, mut s) = session(&SCHEMA);
    ok(&mut s, "create table lg (a int)");
    ok(&mut s, "insert into lg values (1), (2)");
    ok(
        &mut s,
        "create rule r as on insert to s.t do also with w as (select s.f() + 1 x) \
         delete from lg using w where lg.a = w.x",
    );
    ok(&mut s, "alter schema s rename to \"s.y\"");
    ok(&mut s, "insert into \"s.y\".t values (1)");
    assert_eq!(one(&mut s, "select string_agg(a::text, ',') from lg"), "1");
}
