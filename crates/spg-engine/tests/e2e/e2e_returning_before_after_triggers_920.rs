//! 9.2.0 — the RETURNING of an INSERT, UPDATE or DELETE is read once its
//! rows are written, before the keys' actions, DO ALSO rules and AFTER row
//! triggers run: a setting those change is not seen by the statement's own
//! RETURNING, a setting a BEFORE row trigger changes is. SPG read it after
//! all of them. Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

fn steps(e: &mut Engine, steps: &[(&str, &str)]) {
    for (sql, want) in steps {
        assert_eq!(run(e, sql), *want, "{sql}");
    }
}

/// `ta` with an AFTER row trigger that logs and sets `my.x` (a plain set).
fn logged_table() -> Engine {
    let mut e = Engine::new();
    steps(
        &mut e,
        &[
            ("set my.x = '0'", ""),
            ("create table lg(t text)", ""),
            ("create table ta(a int primary key, b int)", ""),
            (
                "create function trg_p() returns trigger language plpgsql as $$begin \
                 insert into lg values (tg_op); \
                 perform set_config('my.x', lower(tg_op) || coalesce(new.a, old.a), false); \
                 return null; end$$",
                "",
            ),
            (
                "create trigger p after insert or update or delete on ta \
                 for each row execute function trg_p()",
                "",
            ),
        ],
    );
    e
}

#[test]
fn an_after_row_trigger_runs_after_returning() {
    let mut e = logged_table();
    steps(
        &mut e,
        &[
            (
                "insert into ta values (1, 1), (2, 1) \
                 returning 'X1', a, current_setting('my.x'), (select count(*) from lg)",
                "X1|1|0|0\nX1|2|0|0",
            ),
            (
                "select current_setting('my.x'), (select count(*) from lg)",
                "insert2|2",
            ),
            ("set my.x = '0'", ""),
            (
                "update ta set b = 2 where a = 1 \
                 returning 'X2', a, current_setting('my.x'), (select count(*) from lg)",
                "X2|1|0|2",
            ),
            ("set my.x = '0'", ""),
            (
                "delete from ta where a = 2 \
                 returning 'X3', a, current_setting('my.x'), (select count(*) from lg)",
                "X3|2|0|3",
            ),
        ],
    );
}

#[test]
fn an_on_conflict_update_runs_its_after_trigger_after_returning() {
    let mut e = logged_table();
    steps(
        &mut e,
        &[
            ("insert into ta values (1, 1), (2, 1)", ""),
            ("update ta set b = 2 where a = 1", ""),
            ("delete from ta where a = 2", ""),
            ("set my.x = '0'", ""),
            (
                "insert into ta values (1, 5) on conflict (a) do update set b = excluded.b \
                 returning 'X4', a, b, current_setting('my.x'), (select count(*) from lg)",
                "X4|1|5|0|4",
            ),
            ("set my.x = '0'", ""),
            (
                "insert into ta values (1, 5) on conflict do nothing \
                 returning 'X5', a, current_setting('my.x')",
                "",
            ),
            ("select current_setting('my.x')", "0"),
        ],
    );
}

#[test]
fn a_key_action_runs_after_returning() {
    let mut e = Engine::new();
    steps(
        &mut e,
        &[
            ("create table lg(t text)", ""),
            ("create table par(id int primary key)", ""),
            (
                "create table kid(id int references par on delete cascade on update cascade)",
                "",
            ),
            (
                "create function trg_k() returns trigger language plpgsql as $$begin \
                 insert into lg values ('kid ' || tg_op); \
                 perform set_config('my.x', 'kid' || old.id, false); \
                 if tg_op = 'DELETE' then return old; end if; return new; end$$",
                "",
            ),
            (
                "create trigger k before delete or update on kid \
                 for each row execute function trg_k()",
                "",
            ),
            ("insert into par values (1), (2)", ""),
            ("insert into kid values (1), (2)", ""),
            ("set my.x = '0'", ""),
            (
                "delete from par where id = 1 \
                 returning 'X6', id, current_setting('my.x'), (select count(*) from kid)",
                "X6|1|0|2",
            ),
            ("set my.x = '0'", ""),
            (
                "update par set id = 20 where id = 2 returning 'X7', id, \
                 current_setting('my.x'), (select count(*) from kid where id = 20)",
                "X7|20|0|0",
            ),
            (
                "select current_setting('my.x'), (select count(*) from kid where id = 20)",
                "kid2|1",
            ),
        ],
    );
}

#[test]
fn a_before_row_trigger_still_runs_before_returning() {
    let mut e = Engine::new();
    steps(
        &mut e,
        &[
            ("set my.x = '0'", ""),
            ("create table tb(a int)", ""),
            (
                "create function trg_b() returns trigger language plpgsql as $$begin \
                 perform set_config('my.x', 'before' || new.a, false); return new; end$$",
                "",
            ),
            (
                "create trigger b before insert on tb for each row execute function trg_b()",
                "",
            ),
            (
                "insert into tb values (7) returning 'X8', a, current_setting('my.x')",
                "X8|7|before7",
            ),
        ],
    );
}

#[test]
fn an_insert_through_a_view_reads_returning_before_the_after_trigger() {
    let mut e = logged_table();
    steps(
        &mut e,
        &[
            ("create view va as select a, b from ta", ""),
            (
                "insert into va values (9, 9), (10, 10) \
                 returning 'X9', a, current_setting('my.x'), (select count(*) from lg)",
                "X9|9|0|0\nX9|10|0|0",
            ),
            (
                "select current_setting('my.x'), (select count(*) from lg)",
                "insert10|2",
            ),
        ],
    );
}

#[test]
fn a_row_by_row_insert_reads_returning_between_its_before_and_after_triggers() {
    let mut e = logged_table();
    steps(
        &mut e,
        &[
            (
                "create function trg_b() returns trigger language plpgsql as $$begin \
                 perform set_config('my.x', 'before' || new.a, false); return new; end$$",
                "",
            ),
            (
                "create trigger b before insert on ta for each row execute function trg_b()",
                "",
            ),
            (
                "insert into ta values (1, 1) \
                 returning 'R1', a, current_setting('my.x'), (select count(*) from lg)",
                "R1|1|before1|0",
            ),
            (
                "select current_setting('my.x'), (select count(*) from lg)",
                "insert1|1",
            ),
        ],
    );
}

#[test]
fn a_do_also_rule_runs_after_returning() {
    let mut e = Engine::new();
    steps(
        &mut e,
        &[
            ("set my.x = '0'", ""),
            ("create table tr(a int)", ""),
            ("create table lg2(a int)", ""),
            (
                "create function trg_r() returns trigger language plpgsql as $$begin \
                 perform set_config('my.x', 'rule' || new.a, false); return new; end$$",
                "",
            ),
            (
                "create trigger r before insert on lg2 for each row execute function trg_r()",
                "",
            ),
            (
                "create rule r_also as on insert to tr do also insert into lg2 values (new.a)",
                "",
            ),
            (
                "insert into tr values (1), (2) \
                 returning 'X10', a, current_setting('my.x'), (select count(*) from lg2)",
                "X10|1|0|0\nX10|2|0|0",
            ),
            (
                "select current_setting('my.x'), (select count(*) from lg2)",
                "rule2|2",
            ),
        ],
    );
}
