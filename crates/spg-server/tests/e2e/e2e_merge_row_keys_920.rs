//! 9.2.0 — MERGE checks at its end what PostgreSQL 18.6 checks at the end
//! of the statement: the foreign keys of the rows its UPDATE actions wrote,
//! their ON UPDATE actions, and the deferrable keys not deferred. MERGE
//! writes one action at a time when the target has BEFORE row triggers, and
//! a run of actions of one kind at a time otherwise, and it checked these
//! keys for each, so a key one action frees and a later one takes over
//! failed with 23503 or 23505, and a self-referencing ON UPDATE CASCADE
//! failed with 23503. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};
use crate::e2e_trigger_row_keys_920::{function, refused, rows, trigger_on};

#[test]
fn a_merge_with_before_triggers_takes_its_keys_at_the_end() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    function(&mut s);
    ok(
        &mut s,
        "create table tr (id int primary key, parent int references tr(id) on update cascade)",
    );
    ok(&mut s, "insert into tr values (1, null), (2, 1)");
    trigger_on(&mut s, "tr");
    ok(
        &mut s,
        "merge into tr using (values (1), (2)) s(id) on tr.id = s.id \
         when matched then update set id = tr.id + 10",
    );
    assert_eq!(
        rows(&mut s, "select id, parent from tr order by id"),
        "11|NULL 12|11"
    );
    // the cascade's own UPDATE fires the trigger on the row it rewrites
    assert_eq!(
        rows(&mut s, "select s from lg order by n"),
        "tr (1,) tr (2,1) tr (12,1)"
    );
    // NO ACTION: row 2 takes over the key row 1 lets go
    ok(&mut s, "create table p (id int primary key)");
    ok(&mut s, "create table c (pid int references p(id))");
    ok(&mut s, "insert into p values (1), (2)");
    ok(&mut s, "insert into c values (1)");
    trigger_on(&mut s, "p");
    ok(
        &mut s,
        "merge into p using (values (1, 3), (2, 1)) s(o, n) on p.id = s.o \
         when matched then update set id = s.n",
    );
    assert_eq!(rows(&mut s, "select id from p order by id"), "1 3");
    let gone = "merge into p using (values (1)) s(o) on p.id = s.o \
                when matched then update set id = 20";
    assert_eq!(refused(&mut s, gone), "23503");
    assert_eq!(rows(&mut s, "select id from p order by id"), "1 3");
    // row 1 refers to a key row 2 takes
    ok(
        &mut s,
        "create table sr (id int primary key, parent int references sr(id))",
    );
    ok(&mut s, "insert into sr values (1, null), (2, null)");
    trigger_on(&mut s, "sr");
    ok(
        &mut s,
        "merge into sr using (values (1), (2)) s(id) on sr.id = s.id when matched then \
         update set id = case sr.id when 2 then 5 else sr.id end, \
         parent = case sr.id when 1 then 5 end",
    );
    assert_eq!(
        rows(&mut s, "select id, parent from sr order by id"),
        "1|5 5|NULL"
    );
    ok(
        &mut s,
        "create table u (k int unique deferrable initially immediate)",
    );
    ok(
        &mut s,
        "create table ex (k int, exclude using btree (k with =) deferrable initially immediate)",
    );
    ok(&mut s, "create table un (k int unique)");
    for (table, code, ends) in [
        ("u", "23505", true),
        ("ex", "23P01", true),
        ("un", "23505", false),
    ] {
        ok(&mut s, &format!("insert into {table} values (1), (2)"));
        trigger_on(&mut s, table);
        let up = format!(
            "merge into {table} using (values (1), (2)) s(k) on {table}.k = s.k \
             when matched then update set k = {table}.k + 1"
        );
        let look = format!("select k from {table} order by k");
        if !ends {
            // not deferrable: row by row, as PostgreSQL checks it
            assert_eq!(refused(&mut s, &up), code, "{table}");
            assert_eq!(rows(&mut s, &look), "1 2", "{table}");
            continue;
        }
        ok(&mut s, &up);
        assert_eq!(rows(&mut s, &look), "2 3", "{table}");
        let dup = format!(
            "merge into {table} using (values (3)) s(k) on {table}.k = s.k \
             when matched then update set k = 2"
        );
        assert_eq!(refused(&mut s, &dup), code, "{table}");
        assert_eq!(rows(&mut s, &look), "2 3", "{table}");
    }
}

#[test]
fn a_merge_inserting_between_its_updates_takes_its_keys_at_the_end() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(
        &mut s,
        "create table tr (id int primary key, parent int references tr(id) on update cascade)",
    );
    ok(&mut s, "insert into tr values (1, null), (2, 1)");
    ok(
        &mut s,
        "merge into tr using (values (1), (50), (2)) s(id) on tr.id = s.id \
         when matched then update set id = tr.id + 10 \
         when not matched then insert values (s.id, null)",
    );
    assert_eq!(
        rows(&mut s, "select id, parent from tr order by id"),
        "11|NULL 12|11 50|NULL"
    );
    ok(&mut s, "create table p (id int primary key)");
    ok(&mut s, "create table c (pid int references p(id))");
    ok(&mut s, "insert into p values (1), (2)");
    ok(&mut s, "insert into c values (1)");
    ok(
        &mut s,
        "merge into p using (values (1, 3), (60, 60), (2, 1)) s(o, n) on p.id = s.o \
         when matched then update set id = s.n when not matched then insert values (s.n)",
    );
    assert_eq!(rows(&mut s, "select id from p order by id"), "1 3 60");
    ok(
        &mut s,
        "create table u (k int unique deferrable initially immediate)",
    );
    ok(&mut s, "insert into u values (1), (2)");
    ok(
        &mut s,
        "merge into u using (values (1), (70), (2)) s(k) on u.k = s.k \
         when matched then update set k = u.k + 1 when not matched then insert values (s.k)",
    );
    assert_eq!(rows(&mut s, "select k from u order by k"), "2 3 70");
}

pub(super) fn start_copied(
    dir: &std::path::Path,
) -> (crate::common::ChildGuard, std::net::TcpStream) {
    let (child, addrs) = crate::common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .env("SPG_MVCC_INPLACE", "0")
        .with_pgwire()
        .spawn();
    let connection = crate::e2e_table_locks_920::connect(&addrs.pgwire.unwrap());
    (crate::common::ChildGuard(child), connection)
}

#[test]
fn copied_merge_rechecks_a_replaced_parent_key_at_statement_end() {
    let dir = unique_dir();
    let (child, mut s) = start_copied(&dir);
    for sql in [
        "create table p (id int primary key)",
        "create table c (pid int references p)",
        "insert into p values (1)",
        "insert into c values (1)",
        "merge into p using (values (1,5),(3,1)) s(old_id, new_id) on p.id = s.old_id
          when matched then update set id = s.new_id
          when not matched then insert values (s.new_id)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(rows(&mut s, "select id from p order by id"), "1 5");
    assert_eq!(
        refused(
            &mut s,
            "merge into p using (values (1)) s(id) on p.id = s.id
             when matched then update set id = 9",
        ),
        "23503"
    );
    drop(s);
    drop(child);
    let (_child, mut s) = start_copied(&dir);
    assert_eq!(rows(&mut s, "select id from p order by id"), "1 5");
    assert_eq!(rows(&mut s, "select pid from c"), "1");
}

#[test]
fn copied_merge_checks_inserted_references_after_rows_shift() {
    let dir = unique_dir();
    let (_child, mut s) = start_copied(&dir);
    ok(
        &mut s,
        "create table r (id int primary key, pid int references r)",
    );
    ok(&mut s, "insert into r values (3,null), (4,null), (2,null)");
    let statement = "merge into r using (values (1,1,5),(3,3,null::int),(2,5,null))           s(old_id, new_id, pid) on r.id = s.old_id
          when matched and s.old_id = 3 then delete
          when matched then update set id = s.new_id
          when not matched then insert values (s.new_id,s.pid)";
    ok(&mut s, statement);
    assert_eq!(
        rows(&mut s, "select id,pid from r order by id"),
        "1|5 4|NULL 5|NULL"
    );
    assert_eq!(
        refused(
            &mut s,
            "merge into r using (values (9,99),(4,null::int),(5,null)) s(id,pid)
             on r.id = s.id
             when matched and s.id = 4 then delete
             when matched then update set pid = r.pid
             when not matched then insert values (s.id,s.pid)",
        ),
        "23503"
    );
    assert_eq!(
        rows(&mut s, "select id,pid from r order by id"),
        "1|5 4|NULL 5|NULL"
    );
}

#[test]
fn copied_merge_insert_single_branch_resolves_same_statement_keys() {
    let dir = unique_dir();
    let (child, mut s) = start_copied(&dir);
    ok(
        &mut s,
        "create table ordinary (id int primary key, parent int references ordinary)",
    );
    ok(&mut s, "insert into ordinary values (1,2),(2,1),(3,null)");
    let contents = "1|2 2|1 3|NULL";
    assert_eq!(rows(&mut s, "select * from ordinary order by id"), contents);
    ok(
        &mut s,
        "create table single_row (id int primary key, parent int references single_row)",
    );
    ok(
        &mut s,
        "merge into single_row t using (values (1,1)) s(id,parent) on t.id=s.id
                when not matched then insert values (s.id,s.parent)",
    );
    assert_eq!(rows(&mut s, "select * from single_row"), "1|1");
    ok(
        &mut s,
        "create table single_branch (id int primary key, parent int references single_branch)",
    );
    let mut returned = ok(
        &mut s,
        "merge into single_branch t using (values (1,2),(2,1),(3,null)) s(id,parent) on t.id=s.id
         when not matched then insert values (s.id,s.parent) returning t.id,t.parent",
    );
    returned.sort_unstable();
    assert_eq!(returned.join(" "), contents);
    drop(s);
    drop(child);
    let (_child, mut s) = start_copied(&dir);
    assert_eq!(
        rows(&mut s, "select * from single_branch order by id"),
        contents
    );
}
