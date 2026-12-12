//! 9.2.0 — a bare name the search path does not reach when the statement
//! starts is missing for the whole statement. A call that later moves the
//! path to the name's schema does not bring it back: PostgreSQL 18.6 says
//! relation "plain" does not exist, SPG looked the name up again after the
//! call and read the table. Catalog relations and a session's temporary
//! tables still read under an empty path. Every expected answer is
//! PostgreSQL 18.6's.

use spg_engine::Engine;

use crate::e2e_statement_binds_relations_920::{check, setup};

#[test]
fn a_name_the_path_does_not_reach_stays_missing() {
    let mut e = Engine::new();
    setup(
        &mut e,
        &[
            "create table plain (id int)",
            "insert into plain values (1),(2)",
            "create table d (id int)",
            "create function f_pub() returns int language plpgsql as \
             $$begin perform set_config('search_path','public',true); return 1; end$$",
            "create function trg() returns trigger language plpgsql as \
             $$begin perform set_config('search_path','nowhere',true); return new; end$$",
            "create trigger tg before insert on d for each row execute function trg()",
            "set search_path = ''",
        ],
    );
    check(
        &mut e,
        &[
            (
                "select 'M1', public.f_pub(), (select count(*) from plain)",
                "ERROR: 42P01: relation \"plain\" does not exist",
            ),
            (
                "select 'M2', public.f_pub(), (select count(*) from public.plain)",
                "M2|1|2",
            ),
            (
                "insert into public.d values (1),(2) returning 'M3', id",
                "M3|1\\nM3|2",
            ),
            (
                "insert into public.plain select public.f_pub() from public.plain \
                 returning 'M4', id",
                "M4|1\\nM4|1",
            ),
        ],
        true,
        false,
    );
}

#[test]
fn catalog_and_temporary_relations_read_under_an_empty_path() {
    let mut e = Engine::new();
    setup(
        &mut e,
        &[
            "create function f1() returns int language sql as 'select 1'",
            "create temp table tt (a int)",
            "insert into tt values (1)",
            "set search_path = ''",
        ],
    );
    let missing = "ERROR: 42P01: relation \"nosuch\" does not exist";
    check(
        &mut e,
        &[
            ("select count(*) >= 0 from pg_locks", "t"),
            // an engine with no client sessions lists none
            ("select count(*) >= 0 from pg_stat_activity", "t"),
            ("select count(*) >= 1 from pg_class", "t"),
            ("select count(*) from tt", "1"),
            ("insert into nosuch values (1)", missing),
            ("update nosuch set a = 1", missing),
            ("delete from nosuch", missing),
        ],
        false,
        false,
    );
}
