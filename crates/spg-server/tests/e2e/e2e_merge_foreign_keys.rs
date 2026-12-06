//! Foreign key timing across MERGE actions, as observed on PostgreSQL 18.6.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};
use crate::e2e_trigger_row_keys_920::{refused, rows};

#[test]
fn merge_delete_no_action_accepts_the_key_from_an_update() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "create table p (id int primary key, payload text)");
    ok(
        &mut s,
        "create table c (pid int references p on delete no action)",
    );
    ok(&mut s, "insert into p values (1, 'old'), (2, 'new')");
    ok(&mut s, "insert into c values (1)");
    let replace = "merge into p using (values (1, 0), (2, 1)) s(o, n) on p.id = s.o \
                   when matched and s.n = 0 then delete when matched then update set id = s.n";
    ok(&mut s, replace);
    let contents = "select id, payload from p order by id";
    assert_eq!(rows(&mut s, contents), "1|new");
    assert_eq!(rows(&mut s, "select pid from c"), "1");

    let remove = "merge into p using (values (1)) s(o) on p.id = s.o when matched then delete";
    assert_eq!(refused(&mut s, remove), "23503");
    assert_eq!(rows(&mut s, contents), "1|new");
}

#[test]
fn merge_delete_restrict_rejects_the_key_from_an_update() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "create table p (id int primary key)");
    ok(
        &mut s,
        "create table c (pid int references p on delete restrict)",
    );
    ok(&mut s, "insert into p values (1), (2)");
    ok(&mut s, "insert into c values (1)");
    let replace = "merge into p using (values (1, 0), (2, 1)) s(o, n) on p.id = s.o \
                   when matched and s.n = 0 then delete when matched then update set id = s.n";
    assert_eq!(refused(&mut s, replace), "23001");
    assert_eq!(rows(&mut s, "select id from p order by id"), "1 2");
    assert_eq!(rows(&mut s, "select pid from c"), "1");
}

#[test]
fn merge_update_no_action_accepts_the_key_from_an_insert() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "create table p (id int primary key, payload text)");
    ok(
        &mut s,
        "create table c (pid int references p on update no action)",
    );
    ok(&mut s, "insert into p values (1, 'old')");
    ok(&mut s, "insert into c values (1)");
    let replace = "merge into p using (values (1, 5), (3, 1)) s(o, n) on p.id = s.o \
                   when matched then update set id = s.n \
                   when not matched then insert values (s.n, 'new')";
    ok(&mut s, replace);
    let contents = "select id, payload from p order by id";
    assert_eq!(rows(&mut s, contents), "1|new 5|old");
    assert_eq!(rows(&mut s, "select pid from c"), "1");

    let remove = "merge into p using (values (1)) s(o) on p.id = s.o                   when matched then update set id = 3";
    assert_eq!(refused(&mut s, remove), "23503");
    assert_eq!(rows(&mut s, contents), "1|new 5|old");
}

#[test]
fn merge_update_restrict_rejects_the_key_from_an_insert() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "create table p (id int primary key)");
    ok(
        &mut s,
        "create table c (pid int references p on update restrict)",
    );
    ok(&mut s, "insert into p values (1)");
    ok(&mut s, "insert into c values (1)");
    let replace = "merge into p using (values (1, 5), (3, 1)) s(o, n) on p.id = s.o \
                   when matched then update set id = s.n when not matched then insert values (s.n)";
    assert_eq!(refused(&mut s, replace), "23001");
    assert_eq!(rows(&mut s, "select id from p order by id"), "1");
    assert_eq!(rows(&mut s, "select pid from c"), "1");
}
