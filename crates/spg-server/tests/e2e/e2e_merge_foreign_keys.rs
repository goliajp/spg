//! Foreign key timing across MERGE actions, as observed on PostgreSQL 18.6.

use crate::e2e_drop_column_920::start;
use crate::e2e_merge_row_keys_920::start_copied;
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

#[test]
fn merge_insert_can_reference_the_key_from_a_later_update() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let mut guard = crate::common::ChildGuard(child);
    ok(
        &mut s,
        "create table r (id int primary key, pid int references r)",
    );
    ok(&mut s, "insert into r values (2, null)");
    ok(
        &mut s,
        "merge into r using (values (1, 1, 5), (2, 5, null::int)) s(o, n, pid) on r.id = s.o \
         when matched then update set id = s.n when not matched then insert values (s.n, s.pid)",
    );
    let contents = "select id, pid from r order by id";
    assert_eq!(rows(&mut s, contents), "1|5 5|NULL");
    let missing = "merge into r using (values (9, 9, 99), (5, 6, null::int)) s(o, n, pid) on r.id = s.o \
                   when matched then update set id = s.n when not matched then insert values (s.n, s.pid)";
    assert_eq!(refused(&mut s, missing), "23503");
    assert_eq!(rows(&mut s, contents), "1|5 5|NULL");

    guard.0.kill().unwrap();
    guard.0.wait().unwrap();
    let (child, mut s) = start(&dir);
    guard.0 = child;
    assert_eq!(rows(&mut s, contents), "1|5 5|NULL");
}

#[test]
fn merge_insert_preserves_deferral_to_commit() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(
        &mut s,
        "create table r (id int primary key, pid int references r deferrable initially deferred)",
    );
    let merge = "merge into r using (values (1, 5)) s(id, pid) on r.id = s.id \
                 when not matched then insert values (s.id, s.pid)";
    ok(&mut s, "begin");
    ok(&mut s, merge);
    let contents = "select id, pid from r order by id";
    assert_eq!(rows(&mut s, contents), "1|5");
    assert_eq!(refused(&mut s, "commit"), "23503");
    assert_eq!(rows(&mut s, contents), "");

    ok(&mut s, "begin");
    ok(&mut s, merge);
    ok(&mut s, "insert into r values (5, null)");
    ok(&mut s, "commit");
    assert_eq!(rows(&mut s, contents), "1|5 5|NULL");
}

#[test]
fn merge_insert_checks_deferrable_keys_after_the_other_actions() {
    for (constraint, code) in [
        ("unique (k) deferrable initially immediate", "23505"),
        (
            "exclude using btree (k with =) deferrable initially immediate",
            "23P01",
        ),
    ] {
        let (child, mut s) = start(&unique_dir());
        let _guard = crate::common::ChildGuard(child);
        ok(
            &mut s,
            &format!("create table r (id int primary key, k int, {constraint})"),
        );
        ok(&mut s, "insert into r values (2, 1)");
        ok(
            &mut s,
            "merge into r using (values (1, 1), (2, 2)) s(id, k) on r.id = s.id              when matched then update set k = s.k when not matched then insert values (s.id, s.k)",
        );
        let contents = "select id, k from r order by id";
        assert_eq!(rows(&mut s, contents), "1|1 2|2");
        let duplicate = "merge into r using (values (3, 2)) s(id, k) on r.id = s.id                          when not matched then insert values (s.id, s.k)";
        assert_eq!(refused(&mut s, duplicate), code);
        assert_eq!(rows(&mut s, contents), "1|1 2|2");
    }
}

#[test]
fn copied_merge_insert_checks_keys_across_branches_before_after_triggers() {
    let dir = unique_dir();
    let (child, mut s) = start_copied(&dir);
    for sql in [
        "create table branch (id int primary key, parent int references branch)",
        "create table audit (id int, visible int)",
        "create function audit_branch() returns trigger language plpgsql as $$
         begin
           insert into audit select new.id, count(*)::int from branch;
           return new;
         end;
         $$",
        "create trigger audit_branch after insert on branch
         for each row execute function audit_branch()",
    ] {
        ok(&mut s, sql);
    }
    ok(
        &mut s,
        "merge into branch t using (values (1,2),(2,1),(3,null)) s(id,parent) on t.id=s.id
         when not matched and s.id=1 then insert values (s.id,s.parent)
         when not matched then insert values (s.id,s.parent)",
    );
    let contents = "select * from branch order by id";
    let audit = "select * from audit order by id";
    assert_eq!(rows(&mut s, contents), "1|2 2|1 3|NULL");
    assert_eq!(rows(&mut s, audit), "1|3 2|3 3|3");
    assert_eq!(
        refused(
            &mut s,
            "merge into branch t using (values (4,null::int),(5,99)) s(id,parent) on t.id=s.id
             when not matched and s.id=4 then insert values (s.id,s.parent)
             when not matched then insert values (s.id,s.parent) returning t.id,t.parent",
        ),
        "23503"
    );
    assert_eq!(rows(&mut s, contents), "1|2 2|1 3|NULL");
    assert_eq!(rows(&mut s, audit), "1|3 2|3 3|3");

    drop(s);
    drop(child);
    let (_child, mut s) = start_copied(&dir);
    assert_eq!(rows(&mut s, contents), "1|2 2|1 3|NULL");
    assert_eq!(rows(&mut s, audit), "1|3 2|3 3|3");
}
