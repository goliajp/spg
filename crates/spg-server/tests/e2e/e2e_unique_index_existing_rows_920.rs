//! 9.2.0 — CREATE UNIQUE INDEX checks the rows already there by the key
//! the index enforces, over the rows the statement sees, as PostgreSQL
//! 18.6 does. An index on `lower(s)` over 'A' and 'a' was built (9.1.0 the
//! same), and an insert of 'B' then refused; a unique index on a column
//! whose duplicate had been deleted was refused, in the same transaction
//! too.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{connect, err_detail, ok, unique_dir};

#[test]
fn a_unique_index_checks_the_rows_there_by_its_own_key() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "create table u (s text, n int)",
        "insert into u values ('A', 1), ('a', 2)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, name, key) in [
        (
            "create unique index uq on u (lower(s))",
            "uq",
            "Key (lower(s))=(a)",
        ),
        ("create unique index uq3 on u ((1))", "uq3", "Key ((1))=(1)"),
    ] {
        assert_eq!(
            err_detail(&mut s, sql),
            (
                format!("23505 could not create unique index \"{name}\""),
                format!("{key} is duplicated.")
            ),
            "{sql}"
        );
    }
    for sql in [
        "create unique index uq2 on u (n, lower(s))",
        "create unique index uq4 on u (n)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err_detail(&mut s, "insert into u values ('B', 2)"),
        (
            "23505 duplicate key value violates unique constraint \"uq4\"".into(),
            "Key (n)=(2) already exists.".into()
        )
    );
    assert_eq!(
        ok(
            &mut s,
            "select indexname from pg_indexes where tablename = 'u' order by 1"
        ),
        ["uq2", "uq4"]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_deleted_duplicate_is_no_duplicate() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "create table u (s text, n int)",
        "insert into u values ('a', 1), ('a', 2)",
        "delete from u where n = 2",
        "create unique index u1 on u (s)",
        "create table v (s text, n int)",
        "insert into v values ('A', 1), ('a', 2)",
        "delete from v where n = 2",
        "create unique index v1 on v (lower(s))",
        "create table w (s text, n int)",
        "insert into w values ('a', 1), ('a', 2)",
        "begin",
        "delete from w where n = 1",
        "create unique index w1 on w (s)",
        "rollback",
        "create table q (s text, n int)",
        "insert into q values ('a', 1), ('a', 2)",
        "update q set s = 'b' where n = 2",
        "create unique index q1 on q (s)",
        // a row the predicate leaves out, and NULLs, are no duplicates
        "create table pp (n int)",
        "insert into pp values (1), (1), (2)",
        "create unique index pp1 on pp (n) where n > 1",
        "create table nn (n int)",
        "insert into nn values (null), (null)",
        "create unique index nn1 on nn (n)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err_detail(
            &mut s,
            "create unique index nn2 on nn (n) nulls not distinct"
        ),
        (
            "23505 could not create unique index \"nn2\"".into(),
            "Key (n)=(null) is duplicated.".into()
        )
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

// The DETAIL shows a column's value as stored, not the key it sorts by
// under the database's collation.
#[test]
fn a_duplicated_key_shows_the_value_stored() {
    let dir = unique_dir();
    let (mut child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .env("SPG_LC_COLLATE", "en_US.utf8")
        .spawn();
    let mut s = connect(&addrs.pgwire.expect("pgwire"));
    for sql in [
        "create table tt (s text)",
        "insert into tt values ('Ab'), ('Ab')",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err_detail(&mut s, "create unique index tt1 on tt (s)"),
        (
            "23505 could not create unique index \"tt1\"".into(),
            "Key (s)=(Ab) is duplicated.".into()
        )
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
