//! A name written with its schema means the relation, never a CTE of the
//! same name: `with nr as (…) select … from public.nr` reads the table, in
//! every statement that can carry a WITH and in a trigger reading its
//! transition table. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};
use std::net::TcpStream;

fn session() -> (crate::common::ChildGuard, TcpStream) {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "create table nr (x int)",
        "insert into nr values (1), (2), (3), (4), (5)",
        "create schema s",
        "create table s.nr (x int)",
        "insert into s.nr values (7)",
        "create view vw as select x from nr where x > 3",
        "create table audit (what text, n bigint)",
        "create sequence sq",
    ] {
        ok(&mut s, sql);
    }
    (crate::common::ChildGuard(child), s)
}

#[test]
fn a_select_reads_the_relation_its_schema_names() {
    let (_guard, mut s) = session();
    for (sql, want) in [
        (
            "with nr as (select 1 as x) select count(*) from public.nr",
            "5",
        ),
        (
            "with nr as (select 1 as x) select (select count(*) from nr) * 10 \
             + (select count(*) from public.nr)",
            "15",
        ),
        (
            "with nr as (select 1 as x) select count(*) from nr a join public.nr b on true",
            "5",
        ),
        (
            "with w as (select 1), nr as (select 2 as x) select count(*) from public.nr, w",
            "5",
        ),
        (
            "select (with nr as (select 100 as x) select sum(nr.x) from public.nr)",
            "15",
        ),
        (
            "with nr as (select 100 as x) select sum(public.nr.x) from public.nr",
            "15",
        ),
        (
            "with nr as (select 100 as x) select (select sum(x) from s.nr), (select sum(x) from nr)",
            "7|100",
        ),
        (
            "with vw as (select 1 as x) select count(*) from public.vw",
            "2",
        ),
        (
            "with nr as (select 100 as x) select count(*) from public.nr p join nr on true",
            "5",
        ),
        ("with nr as (select 100 as x) select count(*) from vw", "2"),
        (
            "with pg_am as (select 1 as x) select count(*) > 1 from pg_catalog.pg_am",
            "t",
        ),
        (
            "with sq as (select 99 as last_value) select last_value from public.sq",
            "1",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    for _ in 0..3 {
        ok(&mut s, "select nextval('sq')");
    }
    let sql = "with sq as (select 99 as last_value) select last_value, is_called from public.sq";
    assert_eq!(one(&mut s, sql), "3|t", "a sequence read where it stands");
    ok(&mut s, "set search_path = ''");
    let sql = "with nr as (select 100 as x) select count(*) from public.nr";
    assert_eq!(one(&mut s, sql), "5", "{sql} with an empty search path");
    let sql = "with nr as (select 100 as x) select sum(x) from nr";
    assert_eq!(one(&mut s, sql), "100", "{sql} with an empty search path");
}

#[test]
fn a_write_reads_the_relation_its_schema_names() {
    let (_guard, mut s) = session();
    for sql in [
        "with nr as (select 1 as x) insert into audit select 'ins', count(*) from public.nr",
        "with nr as (select 3 as x) update audit set n = n + (select count(*) from public.nr) \
         where what = 'ins'",
        "with nr as (select 3 as x) delete from audit where n > (select count(*) from public.nr) + 100",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "select what || ':' || n from audit"), "ins:10");
    for sql in [
        "with nr as (select 100 as x) insert into audit select 'q3', sum(public.nr.x) from public.nr",
        "with nr as (select 100 as x) insert into audit select 'q4', sum(nr.x) from public.nr",
    ] {
        ok(&mut s, sql);
    }
    let q =
        "select string_agg(what || ':' || n, ',' order by what) from audit where what like 'q%'";
    assert_eq!(one(&mut s, q), "q3:15,q4:15");
}

#[test]
fn a_transition_table_leaves_the_relation_its_schema_names() {
    let (_guard, mut s) = session();
    for sql in [
        "create table t (id int, v int)",
        "create function au() returns trigger language plpgsql as $$ declare k bigint; begin \
         select count(*) into k from nr; insert into audit select 'stmt', count(*) from nr; \
         insert into audit values ('reader', k); \
         insert into audit select 'public', count(*) from public.nr; return null; end $$",
        "create trigger t_au after insert on t referencing new table as nr \
         for each statement execute function au()",
        "insert into t values (1, 1), (2, 2)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "select string_agg(what || ':' || n, ',' order by what) from audit"
        ),
        "public:5,reader:2,stmt:2"
    );
}

/// A WITH query takes a catalog's bare name (`pg_am`) where it is in scope:
/// from the next query on, from its own body on when RECURSIVE, and not past
/// its statement.
#[test]
fn a_cte_takes_a_catalog_name_in_its_scope() {
    let (_guard, mut s) = session();
    for (sql, want) in [
        (
            "with pg_am as (select 1 as x) select count(*) from pg_am",
            "1",
        ),
        (
            "with recursive pg_am(n) as (select 1 union all select n + 1 from pg_am where n < 4) \
             select count(*) from pg_am",
            "4",
        ),
        (
            "with pg_am as (select count(*) as n from pg_am) select n > 1 from pg_am",
            "t",
        ),
        (
            "with a as (select 1), pg_am as (select 2 as x) select sum(x) from pg_am, a",
            "2",
        ),
        (
            "select (with pg_am as (select 5 as x) select sum(x) from pg_am), \
             (select count(*) > 1 from pg_am)",
            "5|t",
        ),
        (
            "with pg_am as (select 1 as x) select (select count(*) from pg_am), \
             (select count(*) > 1 from pg_catalog.pg_am)",
            "1|t",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
}
