//! The parent side of a foreign key as PostgreSQL 18.6 enforces it: a
//! MERGE's DELETE takes the referencing keys' actions as a DELETE does, a
//! cascade within one table leaves every other row where it was, and
//! RESTRICT refuses with its own SQLSTATE.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

const SELF_REF: [&str; 2] = [
    "create table s (id int primary key, up int references s on delete cascade)",
    "insert into s values (1, null), (2, 1), (3, 2), (4, null), (5, 4)",
];

#[test]
fn a_merge_delete_takes_the_referencing_keys_actions() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create table p (id int primary key, v int)",
        "create table c (id int, pid int references p on delete cascade on update cascade)",
        "create table n (id int, pid int references p on delete set null)",
        "create table r (id int, pid int references p on delete restrict)",
        "insert into p values (1, 0), (2, 0), (3, 0), (4, 0), (5, 0)",
        "insert into c values (10, 1), (11, 2), (12, 3)",
        "insert into n values (20, 1), (21, 4)",
        "insert into r values (30, 5)",
        "merge into p using (values (1), (4)) x(k) on p.id = x.k when matched then delete",
    ] {
        ok(&mut s, sql);
    }
    let c = "select string_agg(id::text || ':' || pid::text, ',' order by id) from c";
    assert_eq!(one(&mut s, c), "11:2,12:3");
    let n =
        "select string_agg(id::text || ':' || coalesce(pid::text, 'n'), ',' order by id) from n";
    assert_eq!(one(&mut s, n), "20:n,21:n");
    ok(
        &mut s,
        "merge into p using (values (2, 'u'), (3, 'd')) x(k, a) on p.id = x.k \
         when matched and x.a = 'u' then update set id = 22 \
         when matched and x.a = 'd' then delete",
    );
    assert_eq!(one(&mut s, c), "11:22");
    let e = err(
        &mut s,
        "merge into p using (values (5)) x(k) on p.id = x.k when matched then delete",
    );
    assert!(e.starts_with("23001 "), "{e}");
    assert_eq!(
        one(
            &mut s,
            "select string_agg(id::text, ',' order by id) from p"
        ),
        "5,22"
    );
    ok(&mut s, "begin");
    ok(&mut s, "savepoint a");
    let e = err(
        &mut s,
        "merge into p using (values (5)) x(k) on p.id = x.k when matched then delete",
    );
    assert!(e.starts_with("23001 "), "{e}");
    ok(&mut s, "rollback to a");
    assert_eq!(
        one(
            &mut s,
            "select string_agg(id::text, ',' order by id) from p"
        ),
        "5,22"
    );
    ok(&mut s, "commit");
}

/// The keys referencing the rows a MERGE deletes act on what its UPDATE
/// actions left: a row it moved off the deleted key stays.
#[test]
fn a_merge_cascade_sees_the_rows_its_updates_wrote() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    let merge = "merge into s using (values (2, 'd'), (3, 'u'), (4, 'd'), (7, 'u')) x(k, a) \
                 on s.id = x.k when matched and x.a = 'd' then delete \
                 when matched and x.a = 'u' then update set up = null";
    let rows =
        "select string_agg(id::text || ':' || coalesce(up::text, 'n'), ',' order by id) from s";
    for in_tx in [false, true] {
        ok(&mut s, "drop table if exists s");
        ok(&mut s, SELF_REF[0]);
        ok(
            &mut s,
            "insert into s values (1, null), (2, 1), (3, 2), (4, null), (5, 4), (6, null), (7, 6)",
        );
        if in_tx {
            ok(&mut s, "begin");
        }
        ok(&mut s, merge);
        assert_eq!(
            one(&mut s, rows),
            "1:n,3:n,6:n,7:n",
            "in a transaction: {in_tx}"
        );
        if in_tx {
            ok(&mut s, "commit");
            assert_eq!(one(&mut s, rows), "1:n,3:n,6:n,7:n");
        }
    }
}

#[test]
fn a_cascade_within_the_table_leaves_the_other_targets_in_place() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    let ids = "select string_agg(id::text, ',' order by id) from s";
    for (i, write) in [
        "delete from s where id in (2, 5)",
        "merge into s using (values (2), (5)) x(k) on s.id = x.k when matched then delete",
    ]
    .into_iter()
    .enumerate()
    {
        for in_tx in [false, true] {
            ok(&mut s, "drop table if exists s");
            SELF_REF.iter().for_each(|sql| drop(ok(&mut s, sql)));
            if in_tx {
                ok(&mut s, "begin");
            }
            ok(&mut s, write);
            assert_eq!(
                one(&mut s, ids),
                "1,4",
                "write {i}, in a transaction: {in_tx}"
            );
            if in_tx {
                ok(&mut s, "commit");
                assert_eq!(one(&mut s, ids), "1,4", "write {i} committed");
            }
        }
    }
}

#[test]
fn restrict_refuses_as_a_restrict_violation() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create table p (id int primary key)",
        "create table r (id int, pid int references p on delete restrict on update restrict)",
        "create table na (id int, pid int references p)",
        "insert into p values (2), (3)",
        "insert into r values (20, 2)",
        "insert into na values (30, 3)",
    ] {
        ok(&mut s, sql);
    }
    for sql in [
        "delete from p where id = 2",
        "update p set id = 4 where id = 2",
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        let got = (*b"CstnD").map(|c| field(&e.body, c));
        let want = [
            "23001",
            "public",
            "r",
            "r_pid_fkey",
            "Key (id)=(2) is referenced from table \"r\".",
        ];
        assert_eq!(got, want.map(|w| Some(w.to_string())), "{sql}");
    }
    let e = err(&mut s, "delete from p where id = 3");
    assert!(e.starts_with("23503 "), "{e}");
}
