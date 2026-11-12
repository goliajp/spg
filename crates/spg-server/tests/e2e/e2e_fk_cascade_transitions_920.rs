//! The rows a foreign key's action writes in a child table are that table's
//! statement triggers' transition tables, as PostgreSQL 18.6 fills them.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{q, unique_dir};

fn run(sqls: &[&str]) -> Vec<String> {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in sqls {
        q(&mut s, sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    q(&mut s, "select what, n, ids from audit order by seq").unwrap()
}

#[test]
fn a_cascade_fills_the_childs_transition_tables() {
    let got = run(&[
        "create table p (id int primary key)",
        "create table c (id int, pid int references p on delete cascade on update cascade)",
        "create table audit (seq serial, what text, n bigint, ids text)",
        "create function ad() returns trigger language plpgsql as $$ begin \
         insert into audit(what, n, ids) select 'del', count(*), \
         string_agg(id::text, ',' order by id) from old_rows; return null; end $$",
        "create function au() returns trigger language plpgsql as $$ begin \
         insert into audit(what, n, ids) select 'upd', count(*), \
         string_agg(pid::text, ',' order by pid) from new_rows; return null; end $$",
        "create trigger c_del after delete on c referencing old table as old_rows \
         for each statement execute function ad()",
        "create trigger c_upd after update on c referencing new table as new_rows \
         for each statement execute function au()",
        "insert into p values (1), (2), (3)",
        "insert into c values (10, 1), (11, 1), (12, 2)",
        "delete from p where id = 1",
        "update p set id = 20 where id = 2",
    ]);
    assert_eq!(got, ["del|2|10,11", "upd|1|20"]);
}

#[test]
fn each_statement_sees_only_the_rows_its_own_cascade_wrote() {
    let got = run(&[
        "create table p (id int primary key)",
        "create table c (id int primary key, pid int references p on delete set null)",
        "create table d (id int, pid int references p on delete cascade)",
        "create table audit (seq serial, what text, n bigint, ids text)",
        "create function an() returns trigger language plpgsql as $$ begin \
         insert into audit(what, n, ids) select 'c', count(*), string_agg(o.id::text \
         || ':' || coalesce(o.pid::text, 'n') || '>' || coalesce(n.pid::text, 'n'), \
         ',' order by o.id) from old_rows o join new_rows n using (id); return null; end $$",
        "create function ad() returns trigger language plpgsql as $$ begin \
         insert into audit(what, n, ids) select 'd', count(*), \
         string_agg(id::text, ',' order by id) from gone; \
         delete from p where id = 3; return null; end $$",
        "create trigger c_upd after update on c referencing old table as old_rows \
         new table as new_rows for each statement execute function an()",
        "create trigger d_del after delete on d referencing old table as gone \
         for each statement execute function ad()",
        "insert into p values (1), (2), (3)",
        "insert into c values (10, 1), (11, 1), (12, 2)",
        "insert into d values (7, 2), (8, 3)",
        "delete from p where id = 1",
        "delete from p where id = 2",
    ]);
    assert_eq!(
        got,
        [
            "c|2|10:1>n,11:1>n",
            "d|0|NULL",
            "c|0|NULL",
            "d|1|8",
            "c|1|12:2>n",
            "d|1|7",
        ]
    );
}

#[test]
fn a_cascade_run_by_a_row_trigger_keeps_the_outer_statements_rows() {
    let got = run(&[
        "create table p (id int primary key)",
        "create table c (id int, pid int references p on delete cascade)",
        "create table q (id int primary key)",
        "create table cq (id int, qid int references q on delete cascade)",
        "create table audit (seq serial, what text, n bigint, ids text)",
        "create function ad() returns trigger language plpgsql as $$ begin \
         insert into audit(what, n, ids) select TG_TABLE_NAME, count(*), \
         string_agg(id::text, ',' order by id) from old_rows; return null; end $$",
        "create function pr() returns trigger language plpgsql as $$ begin \
         delete from q where id = OLD.id; return null; end $$",
        "create trigger p_row after delete on p for each row execute function pr()",
        "create trigger c_del after delete on c referencing old table as old_rows \
         for each statement execute function ad()",
        "create trigger cq_del after delete on cq referencing old table as old_rows \
         for each statement execute function ad()",
        "insert into p values (1)",
        "insert into q values (1)",
        "insert into c values (10, 1)",
        "insert into cq values (20, 1)",
        "delete from p where id = 1",
    ]);
    assert_eq!(got, ["cq|1|20", "c|1|10"]);
}
