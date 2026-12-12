//! 9.2.0 — the names a statement binds when it starts keep their scopes. A
//! WITH query nested in an INSERT's SELECT, in a WITH body or in a FROM
//! subquery hides a table of the same name for that query alone; binding
//! the bare name to the table would read the table's rows instead. And a
//! row trigger that moves the path leaves the rest of the statement on the
//! table the path reached at the start. Every expected answer is
//! PostgreSQL 18.6's.

use spg_engine::Engine;

use crate::e2e_statement_binds_relations_920::{answer, check, setup};

#[test]
fn a_nested_with_query_hides_a_table_of_its_name() {
    let mut e = Engine::new();
    setup(
        &mut e,
        &[
            "create table d (id int, v int)",
            "create table w (x int)",
            "insert into w values (7),(8),(9)",
            "insert into d values (1, 0), (2, 0)",
            "create function f_path() returns int language plpgsql as \
             $$begin perform set_config('search_path','nowhere',true); return 1; end$$",
        ],
    );
    check(
        &mut e,
        &[
            (
                "insert into d with w as (select 1 as x) select 1, (select count(*) from w) \
                 returning 'S1', v",
                "S1|1",
            ),
            (
                "insert into d select 3, (with w as (select 1 as x) select count(*) from w) \
                 returning 'S2', v",
                "S2|1",
            ),
            (
                "with a as (with w as (select 1 x) select (select x from w) y) \
                 update d set v = (select y from a) returning 'S3', id, v",
                "S3|1|1\\nS3|2|1",
            ),
            (
                "with a as (with w as (select 1 x) select (select x from w) y) \
                 delete from d where id = (select y from a) returning 'S4', id",
                "S4|1",
            ),
            (
                "delete from d using (with w as (select 1 as x) select (select x from w) as y) q \
                 where d.id = q.y returning 'S5', d.id",
                "S5|1",
            ),
            (
                "update d set v = q.y + 10 from (with w as (select 2 as x) select (select x from w) \
                 as y) q where d.id = q.y returning 'S6', d.id, v",
                "S6|2|12",
            ),
            (
                "with a as (insert into d select 5, (with w as (select 1 as x) select count(*) \
                 from w) returning v) select 'S7', v from a",
                "S7|1",
            ),
            (
                "with w as (select 1 as x) insert into d select 6, (select count(*) from w) \
                 returning 'S8', v, f_path()",
                "S8|1|1",
            ),
        ],
        true,
        false,
    );
    assert_eq!(answer(&mut e, "select 'S9', count(*) from d"), "S9|2");
}

#[test]
fn a_row_trigger_moving_the_path_leaves_the_statement_on_its_table() {
    let mut e = Engine::new();
    setup(
        &mut e,
        &[
            "create schema s3",
            "create table public.d (id int)",
            "create table s3.d (id int)",
            "create function mv() returns trigger language plpgsql as $$begin perform \
             set_config('search_path','s3',true); if tg_op = 'DELETE' then return old; end if; \
             return new; end$$",
            "create trigger mv before insert or update or delete on public.d for each row \
             execute function mv()",
            "insert into public.d values (1),(2),(3)",
            "insert into s3.d values (1),(2),(3)",
        ],
    );
    let counts = "select (select count(*) from public.d), (select count(*) from s3.d), \
                  (select sum(id) from public.d), (select sum(id) from s3.d)";
    for (sql, want, after) in [
        (
            "delete from d returning 'T1', id",
            "T1|1\\nT1|2\\nT1|3",
            "0|3||6",
        ),
        (
            "update d set id = id + 10 returning 'T2', id",
            "T2|11\\nT2|12\\nT2|13",
            "3|3|36|6",
        ),
        (
            "insert into d values (4),(5) returning 'T3', id",
            "T3|4\\nT3|5",
            "5|3|15|6",
        ),
    ] {
        assert_eq!(answer(&mut e, "begin"), "");
        assert_eq!(answer(&mut e, sql), want, "{sql}");
        assert_eq!(answer(&mut e, counts), after, "{sql}");
        assert_eq!(answer(&mut e, "rollback"), "");
    }
    assert_eq!(answer(&mut e, "show search_path"), "\"$user\", public");
    setup(
        &mut e,
        &[
            "create schema s2",
            "create table s2.u (id int)",
            "create table public.u (id int)",
            "create function mvp() returns trigger language plpgsql as $$begin perform \
             set_config('search_path','public',true); if tg_op = 'DELETE' then return old; \
             end if; return new; end$$",
            "create trigger mv before insert or delete on s2.u for each row execute function mvp()",
            "set search_path = s2, public",
        ],
    );
    let counts = "select (select count(*) from s2.u), (select count(*) from public.u)";
    assert_eq!(answer(&mut e, "begin"), "");
    assert_eq!(
        answer(&mut e, "insert into u values (4),(5) returning 'T4', id"),
        "T4|4\\nT4|5"
    );
    assert_eq!(answer(&mut e, counts), "2|0");
    assert_eq!(answer(&mut e, "rollback"), "");
    assert_eq!(answer(&mut e, "begin"), "");
    setup(
        &mut e,
        &[
            "insert into s2.u values (1),(2)",
            "insert into public.u values (9)",
            "set local search_path = s2, public",
        ],
    );
    assert_eq!(
        answer(&mut e, "delete from u returning 'T5', id"),
        "T5|1\\nT5|2"
    );
    assert_eq!(answer(&mut e, counts), "0|1");
    assert_eq!(answer(&mut e, "rollback"), "");
}

/// Bare columns only the FROM / USING list has are read through that list
/// as written, after the trigger has moved the path.
#[test]
fn a_source_list_read_after_the_path_moved() {
    let mut e = Engine::new();
    setup(
        &mut e,
        &[
            "create schema s2",
            "create table s2.d (id int primary key, v int)",
            "create table s2.src (sid int, w int)",
            "insert into s2.d values (1,1),(2,2),(3,3)",
            "insert into s2.src values (1,10),(2,20)",
            "create function public.trg() returns trigger language plpgsql as $$begin perform \
             set_config('search_path','nowhere',true); if tg_op = 'DELETE' then return old; \
             end if; return new; end$$",
            "create trigger tg before insert or update or delete on s2.d for each row \
             execute function public.trg()",
            "set search_path = s2, public",
        ],
    );
    check(
        &mut e,
        &[
            (
                "update d set v = w + 1 from src where sid = d.id returning 'J2', d.id, v, w",
                "J2|1|11|10\\nJ2|2|21|20",
            ),
            (
                "delete from d using src where sid = d.id returning 'H2', d.id, w",
                "H2|1|10\\nH2|2|20",
            ),
            (
                "insert into d select sid + 100, w from src returning 'I2', id, v",
                "I2|101|10\\nI2|102|20",
            ),
        ],
        true,
        false,
    );
}
