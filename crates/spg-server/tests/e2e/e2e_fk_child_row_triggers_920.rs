//! A foreign key's action on a child table's rows fires the child's row
//! triggers as PostgreSQL 18.6 fires them: BEFORE may change or keep a row
//! (and so its own children), `UPDATE OF` asks after the key columns the
//! action sets, and the child's triggers run between the statement's own,
//! in PostgreSQL's order. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};
use std::net::TcpStream;

fn setup(s: &mut TcpStream, sqls: &[&str]) {
    for sql in sqls {
        ok(s, sql);
    }
}

#[test]
fn the_childs_triggers_run_between_the_statements_own() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    setup(
        &mut s,
        &[
            "create table p (id int primary key)",
            "create table c (id int primary key, pid int references p on delete cascade on update cascade)",
            "create table log (seq serial, what text)",
            "create function lg() returns trigger language plpgsql as $$ begin insert into log(what) values (TG_TABLE_NAME||' '||TG_WHEN||' '||TG_LEVEL||' '||TG_OP||coalesce(' '||OLD.id::text,'')); if TG_LEVEL = 'ROW' then return coalesce(NEW, OLD); end if; return null; end $$",
            "create trigger p_bs before delete or update on p for each statement execute function lg()",
            "create trigger p_br before delete or update on p for each row execute function lg()",
            "create trigger p_ar after delete or update on p for each row execute function lg()",
            "create trigger p_as after delete or update on p for each statement execute function lg()",
            "create trigger c_bs before delete or update on c for each statement execute function lg()",
            "create trigger c_br before delete or update on c for each row execute function lg()",
            "create trigger c_ar after delete or update on c for each row execute function lg()",
            "create trigger c_as after delete or update on c for each statement execute function lg()",
            "insert into p values (1), (2), (3)",
            "insert into c values (10, 1), (11, 1), (12, 2), (13, 3)",
        ],
    );
    let log = "select string_agg(what, ' / ' order by seq) from log";
    ok(&mut s, "delete from p where id = 1");
    assert_eq!(
        one(&mut s, log),
        "p BEFORE STATEMENT DELETE / p BEFORE ROW DELETE 1 / c BEFORE STATEMENT DELETE / \
         c BEFORE ROW DELETE 10 / c BEFORE ROW DELETE 11 / p AFTER ROW DELETE 1 / \
         p AFTER STATEMENT DELETE / c AFTER ROW DELETE 10 / c AFTER ROW DELETE 11 / \
         c AFTER STATEMENT DELETE"
    );
    ok(&mut s, "delete from log");
    ok(&mut s, "update p set id = 30 where id = 3");
    assert_eq!(
        one(&mut s, log),
        "p BEFORE STATEMENT UPDATE / p BEFORE ROW UPDATE 3 / c BEFORE STATEMENT UPDATE / \
         c BEFORE ROW UPDATE 13 / p AFTER ROW UPDATE 3 / p AFTER STATEMENT UPDATE / \
         c AFTER ROW UPDATE 13 / c AFTER STATEMENT UPDATE"
    );
}

#[test]
fn a_before_trigger_keeps_or_changes_a_cascaded_row() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    setup(
        &mut s,
        &[
            "create table p (id int primary key)",
            "create table c (id int primary key, pid int references p on delete cascade on update cascade, note text)",
            "create table g (id int, cid int references c on delete cascade)",
            "create table log (seq serial, what text)",
            "create function keep() returns trigger language plpgsql as $$ begin insert into log(what) values ('keep? '||OLD.id); if OLD.id = 11 then return null; end if; return OLD; end $$",
            "create function mark() returns trigger language plpgsql as $$ begin NEW.note := 'moved from '||OLD.pid; return NEW; end $$",
            "create function lg() returns trigger language plpgsql as $$ begin insert into log(what) values (TG_NAME||' '||TG_TABLE_NAME||' '||OLD.id); return null; end $$",
            "create trigger c_keep before delete on c for each row execute function keep()",
            "create trigger c_mark before update on c for each row execute function mark()",
            "create trigger c_when after delete on c for each row when (OLD.id > 10) execute function lg()",
            "create trigger c_of after update of note on c for each row execute function lg()",
            "create trigger c_ofpid after update of pid on c for each row execute function lg()",
            "create trigger g_del after delete on g for each row execute function lg()",
            "create trigger c_bw before delete on c for each row when (OLD.id < 0) execute function keep()",
            "create trigger c_when2 after delete on c for each row when (OLD.id > 10) execute function lg()",
            "insert into p values (1), (2)",
            "insert into c values (10, 1, null), (11, 1, null), (12, 1, null), (13, 2, null)",
            "insert into g values (100, 10), (101, 11), (102, 12)",
        ],
    );
    ok(&mut s, "delete from p where id = 1");
    let c = "select string_agg(id::text || ':' || coalesce(pid::text, 'n') || ':' \
             || coalesce(note, 'n'), ',' order by id) from c";
    assert_eq!(one(&mut s, c), "11:1:n,13:2:n");
    assert_eq!(
        one(
            &mut s,
            "select string_agg(id::text, ',' order by id) from g"
        ),
        "101"
    );
    ok(&mut s, "update p set id = 20 where id = 2");
    assert_eq!(one(&mut s, c), "11:1:n,13:20:moved from 2");
    assert_eq!(
        one(
            &mut s,
            "select string_agg(what, ' / ' order by seq) from log"
        ),
        "keep? 10 / keep? 11 / keep? 12 / c_when c 12 / c_when2 c 12 / g_del g 100 / \
         g_del g 102 / c_ofpid c 13"
    );
}

#[test]
fn a_merge_cascade_fires_the_childs_row_triggers() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    setup(
        &mut s,
        &[
            "create table s (id int primary key, up int references s on delete cascade)",
            "create table log (seq serial, what text)",
            "create function lg() returns trigger language plpgsql as $$ begin insert into log(what) values (TG_OP||' '||OLD.id); return null; end $$",
            "create trigger s_ad after delete on s for each row execute function lg()",
            "insert into s values (1, null), (2, 1), (3, 2), (4, null), (5, 4), (6, null), (7, 6)",
        ],
    );
    ok(
        &mut s,
        "merge into s using (values (2, 'd'), (3, 'u'), (4, 'd'), (7, 'u')) x(k, a) on s.id = x.k when matched and x.a = 'd' then delete when matched and x.a = 'u' then update set up = null",
    );
    assert_eq!(
        one(&mut s, "select string_agg(what, ',' order by seq) from log"),
        "DELETE 2,DELETE 4,DELETE 5"
    );
}

#[test]
fn a_merge_and_an_upsert_order_the_childs_triggers_too() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    setup(
        &mut s,
        &[
            "create table p (id int primary key)",
            "create table c (id int primary key, pid int references p on delete cascade on update cascade)",
            "create table log (seq serial, what text)",
            "create function lg() returns trigger language plpgsql as $$ begin insert into log(what) values (TG_TABLE_NAME||' '||TG_WHEN||' '||TG_LEVEL||' '||TG_OP||coalesce(' '||OLD.id::text,'')); if TG_LEVEL = 'ROW' then return coalesce(NEW, OLD); end if; return null; end $$",
            "create trigger p_bs before delete or update on p for each statement execute function lg()",
            "create trigger p_br before delete or update on p for each row execute function lg()",
            "create trigger p_ar after delete or update on p for each row execute function lg()",
            "create trigger p_as after delete or update on p for each statement execute function lg()",
            "create trigger c_bs before delete or update on c for each statement execute function lg()",
            "create trigger c_br before delete or update on c for each row execute function lg()",
            "create trigger c_ar after delete or update on c for each row execute function lg()",
            "create trigger c_as after delete or update on c for each statement execute function lg()",
            "create trigger p_bi before insert on p for each row execute function lg()",
            "insert into p values (1), (2), (3)",
            "insert into c values (10, 1), (11, 2), (13, 3)",
        ],
    );
    let log = "select string_agg(what, ' / ' order by seq) from log";
    ok(&mut s, "delete from log");
    ok(
        &mut s,
        "merge into p using (values (1)) x(k) on p.id = x.k when matched then delete",
    );
    assert_eq!(
        one(&mut s, log),
        "p BEFORE STATEMENT DELETE / p BEFORE ROW DELETE 1 / c BEFORE STATEMENT DELETE / \
         c BEFORE ROW DELETE 10 / p AFTER ROW DELETE 1 / p AFTER STATEMENT DELETE / \
         c AFTER ROW DELETE 10 / c AFTER STATEMENT DELETE"
    );
    ok(&mut s, "delete from log");
    ok(
        &mut s,
        "insert into p values (2) on conflict (id) do update set id = 22",
    );
    assert_eq!(
        one(&mut s, log),
        "p BEFORE STATEMENT UPDATE / p BEFORE ROW INSERT / p BEFORE ROW UPDATE 2 / \
         c BEFORE STATEMENT UPDATE / c BEFORE ROW UPDATE 11 / p AFTER ROW UPDATE 2 / \
         p AFTER STATEMENT UPDATE / c AFTER ROW UPDATE 11 / c AFTER STATEMENT UPDATE"
    );
    let c = "select string_agg(id::text || ':' || pid::text, ',' order by id) from c";
    assert_eq!(one(&mut s, c), "11:22,13:3");
}

/// An AFTER row trigger's NULL return skips nothing: the next one fires.
#[test]
fn every_after_row_trigger_fires_whatever_the_last_returned() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    setup(
        &mut s,
        &[
            "create table t (id int primary key, v int)",
            "create table log (seq serial, what text)",
            "create function lg() returns trigger language plpgsql as $$ begin insert into log(what) values (TG_NAME||' '||TG_OP||' '||OLD.id); return null; end $$",
            "create trigger a1 after update or delete on t for each row execute function lg()",
            "create trigger a2 after update or delete on t for each row execute function lg()",
            "insert into t values (1, 0), (2, 0)",
            "insert into t values (1, 5) on conflict (id) do update set v = excluded.v",
            "merge into t using (values (1, 'u'), (2, 'd')) x(k, a) on t.id = x.k when matched and x.a = 'u' then update set v = 9 when matched then delete",
        ],
    );
    assert_eq!(
        one(
            &mut s,
            "select string_agg(what, ' / ' order by seq) from log"
        ),
        "a1 UPDATE 1 / a2 UPDATE 1 / a1 UPDATE 1 / a2 UPDATE 1 / a1 DELETE 2 / a2 DELETE 2"
    );
}
