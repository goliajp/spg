//! `UPDATE OF col` triggers fire as PostgreSQL 18.6 fires them: by the
//! columns the statement writes, whatever the values (`SET a = a` counts, a
//! BEFORE trigger's own change does not), with the stored generated columns
//! computed from them, every one of those when a BEFORE UPDATE row trigger
//! is on the table, and for MERGE every UPDATE action's columns. Expected
//! values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

fn log_after(sqls: &[&str]) -> String {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in sqls {
        ok(&mut s, sql);
    }
    one(
        &mut s,
        "select string_agg(what, ' / ' order by seq) from log",
    )
}

#[test]
fn an_update_of_trigger_asks_what_the_statement_sets() {
    let got = log_after(&[
        "create table c (id int primary key, pid int, note text)",
        "create table log (seq serial, what text)",
        "create function mark() returns trigger language plpgsql as $$ begin NEW.note := 'm'; return NEW; end $$",
        "create function lg() returns trigger language plpgsql as $$ begin insert into log(what) values (TG_NAME||' '||OLD.id); return null; end $$",
        "create trigger c_mark before update on c for each row execute function mark()",
        "create trigger c_of after update of note on c for each row execute function lg()",
        "create trigger c_ofpid after update of pid on c for each row execute function lg()",
        "insert into c values (1, 1, null), (2, 2, null)",
        "update c set pid = 5 where id = 1",
        "update c set pid = pid where id = 2",
    ]);
    assert_eq!(got, "c_ofpid 1 / c_ofpid 2");
}

#[test]
fn generated_columns_merge_and_upsert_count_what_they_set() {
    let got = log_after(&[
        "create table c (id int primary key, a int, b int, g int generated always as (a * 2) stored)",
        "create table log (seq serial, what text)",
        "create function lg() returns trigger language plpgsql as $$ begin insert into log(what) values (TG_NAME||' '||NEW.id); return NEW; end $$",
        "create function setb() returns trigger language plpgsql as $$ begin NEW.b := 99; return NEW; end $$",
        "create trigger b0 before update on c for each row execute function setb()",
        "create trigger ba before update of a on c for each row execute function lg()",
        "create trigger bb before update of b on c for each row execute function lg()",
        "create trigger bg before update of g on c for each row execute function lg()",
        "create trigger xa after update of a on c for each row execute function lg()",
        "create trigger xb after update of b on c for each row execute function lg()",
        "create trigger xg after update of g on c for each row execute function lg()",
        "insert into c (id, a, b) values (1, 1, 1), (2, 2, 2), (3, 3, 3)",
        "update c set a = a where id = 1",
        "insert into c (id, a, b) values (2, 0, 0) on conflict (id) do update set b = 5",
        "merge into c using (values (1, 'a'), (3, 'b')) x(k, w) on c.id = x.k when matched and x.w = 'a' then update set a = 7 when matched then update set b = 8",
    ]);
    assert_eq!(
        got,
        "ba 1 / bg 1 / xa 1 / xg 1 / bb 2 / bg 2 / xb 2 / xg 2 / ba 1 / bb 1 / bg 1 / ba 3 / bb 3 / bg 3 / xa 1 / xb 1 / xg 1 / xa 3 / xb 3 / xg 3"
    );
}

#[test]
fn a_generated_column_counts_when_it_reads_a_set_column() {
    let got = log_after(&[
        "create table c (id int primary key, a int, b int, n int, ga int generated always as (a * 2) stored, gb int generated always as (b * 2) stored)",
        "create table log (seq serial, what text)",
        "create function lg() returns trigger language plpgsql as $$ begin insert into log(what) values (TG_NAME||' '||NEW.id); return NEW; end $$",
        "create trigger xga after update of ga on c for each row execute function lg()",
        "create trigger xgb after update of gb on c for each row execute function lg()",
        "create trigger xn after update of n on c for each row execute function lg()",
        "insert into c (id, a, b, n) values (1, 1, 1, 1), (2, 2, 2, 2)",
        "insert into c (id, a, b, n) values (1, 0, 0, 0) on conflict (id) do update set n = 5",
        "update c set n = 6 where id = 2",
        "update c set b = 6 where id = 2",
    ]);
    assert_eq!(got, "xn 1 / xn 2 / xgb 2");
}

#[test]
fn a_before_trigger_makes_every_generated_column_count() {
    let got = log_after(&[
        "create table c (id int primary key, a int, b int, n int, ga int generated always as (a * 2) stored, gb int generated always as (b * 2) stored)",
        "create table log (seq serial, what text)",
        "create function lg() returns trigger language plpgsql as $$ begin insert into log(what) values (TG_NAME||' '||NEW.id); return NEW; end $$",
        "create trigger xga after update of ga on c for each row execute function lg()",
        "create trigger xgb after update of gb on c for each row execute function lg()",
        "create trigger b0 before update on c for each row execute function lg()",
        "create trigger xn after update of n on c for each row execute function lg()",
        "insert into c (id, a, b, n) values (1, 1, 1, 1), (2, 2, 2, 2)",
        "insert into c (id, a, b, n) values (1, 0, 0, 0) on conflict (id) do update set n = 5",
        "update c set n = 6 where id = 2",
        "update c set b = 6 where id = 2",
    ]);
    assert_eq!(
        got,
        "b0 1 / xga 1 / xgb 1 / xn 1 / b0 2 / xga 2 / xgb 2 / xn 2 / b0 2 / xga 2 / xgb 2"
    );
}
