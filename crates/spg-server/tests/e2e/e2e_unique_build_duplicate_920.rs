//! 9.2.0 — adding a unique index or constraint over rows that repeat a key
//! is refused naming the key as each engine names it. PostgreSQL 18.6
//! reports its first repeat as the earlier row holds it (`1.5`, not the
//! `1.50` beside it) and calls `0` and `-0` one key; SPG named the later
//! row, and built the index over `0` and `-0`. MySQL 9.7.2 answers
//! `Duplicate entry 'Ab' for key 't.u1'`: the earliest row with a twin, in
//! primary key order, as stored rather than folded, joined with `-`, a
//! primary key named `PRIMARY`; SPG sent PostgreSQL's sentence.

use crate::e2e_drop_column_920::start;
use crate::e2e_mysqlwire_query::{auth_open_mode, err_of, exec_ok, spawn};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn a_repeated_key_is_named_as_postgresql_names_it() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(
        &mut s,
        "create table t (id int, s text, f float8, m numeric)",
    );
    ok(
        &mut s,
        "insert into t values (1, 'Ab', 0, 1.5), (2, 'ab', '-0', 1.50), (3, 'x', 1, 2)",
    );
    for (sql, name, detail) in [
        (
            "create unique index u5 on t (f)",
            "u5",
            "Key (f)=(0) is duplicated.",
        ),
        (
            "create unique index u6 on t (m)",
            "u6",
            "Key (m)=(1.5) is duplicated.",
        ),
        (
            "create unique index u2 on t (lower(s))",
            "u2",
            "Key (lower(s))=(ab) is duplicated.",
        ),
        (
            "alter table t add constraint c6 unique (m)",
            "c6",
            "Key (m)=(1.5) is duplicated.",
        ),
    ] {
        assert_eq!(
            err_detail(&mut s, sql),
            (
                format!("23505 could not create unique index \"{name}\""),
                detail.into()
            ),
            "{sql}"
        );
    }
}

#[test]
fn a_repeated_key_is_named_as_mysql_names_it() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "create table t (id int, s varchar(20), n int)");
    exec_ok(
        &mut s,
        "insert into t values (1, 'Ab', 1), (2, 'ab', 1), (3, 'x', null)",
    );
    exec_ok(&mut s, "create table t2 (id int, s varchar(20))");
    exec_ok(
        &mut s,
        "insert into t2 values (1, 'zz'), (2, 'Ab'), (3, 'zZ'), (4, 'ab')",
    );
    exec_ok(
        &mut s,
        "create table t3 (id int primary key, s varchar(20))",
    );
    exec_ok(&mut s, "insert into t3 values (5, 'ab'), (1, 'AB')");
    exec_ok(&mut s, "create table d (id int, f decimal(5,2))");
    exec_ok(&mut s, "insert into d values (1, 1.5), (2, 1.50)");
    for (sql, entry, key) in [
        ("create unique index u1 on t (s)", "Ab", "t.u1"),
        ("create unique index u2 on t (n, s)", "1-Ab", "t.u2"),
        ("alter table t add unique key k1 (s)", "Ab", "t.k1"),
        ("alter table t add constraint c1 unique (s)", "Ab", "t.c1"),
        ("alter table t add primary key (s)", "Ab", "t.PRIMARY"),
        ("create unique index u1 on t2 (s)", "zz", "t2.u1"),
        ("create unique index u1 on t3 (s)", "AB", "t3.u1"),
        ("alter table t3 add unique key k3 (s)", "AB", "t3.k3"),
        ("create unique index uf on d (f)", "1.50", "d.uf"),
    ] {
        assert_eq!(
            err_of(&mut s, sql),
            (
                1062,
                "23000".into(),
                format!("Duplicate entry '{entry}' for key '{key}'")
            ),
            "{sql}"
        );
    }
}
