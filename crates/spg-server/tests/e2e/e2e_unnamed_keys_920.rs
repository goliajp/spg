//! 9.2.0 — a UNIQUE added over columns that already carry a key is a
//! second constraint with its own index, named past the names taken, as
//! PostgreSQL 18.6 (`t_a_key1`) and MySQL 9.7.2 (`a_2`) name it; SPG
//! dropped it without a word. And CREATE TABLE settles its keys as
//! PostgreSQL does: `a int PRIMARY KEY, UNIQUE (a)` left SPG's table with
//! no primary key at all, and two unnamed keys over the same columns got
//! one name between them.

use crate::e2e_drop_column_920::start;
use crate::e2e_mysqlwire_query::{auth_open_mode, exec_ok, query_scalar, spawn};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

fn keys(s: &mut std::net::TcpStream, table: &str) -> Vec<String> {
    ok(
        s,
        &format!(
            "select conname || ':' || contype::text from pg_constraint \
             where conrelid = '{table}'::regclass and contype in ('p', 'u') order by 1"
        ),
    )
}

#[test]
fn a_second_key_over_the_same_columns_is_kept_and_named() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create table p2 (a int, b int, primary key (a), unique (a, b))",
        "alter table p2 add unique (a)",
        "alter table p2 add unique (a)",
        "alter table p2 add constraint p2_a_key2 unique (a)",
        "alter table p2 add unique (a)",
        "create table p3 (a int, unique (a))",
        "create unique index on p3 (a)",
        "alter table p3 add unique (a)",
        "create table p4 (a int)",
        "alter table p4 add constraint k4 unique (a)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        keys(&mut s, "p2"),
        [
            "p2_a_b_key:u",
            "p2_a_key1:u",
            "p2_a_key2:u",
            "p2_a_key3:u",
            "p2_a_key:u",
            "p2_pkey:p"
        ]
    );
    assert_eq!(
        ok(
            &mut s,
            "select indexname from pg_indexes where tablename = 'p3' order by 1"
        ),
        ["p3_a_idx", "p3_a_key", "p3_a_key1"]
    );
    assert_eq!(
        ok(
            &mut s,
            "select indexdef from pg_indexes where indexname = 'p3_a_key1'"
        ),
        ["CREATE UNIQUE INDEX p3_a_key1 ON public.p3 USING btree (a)"]
    );
    assert_eq!(
        ok(
            &mut s,
            "select indexdef from pg_indexes where tablename = 'p4'"
        ),
        ["CREATE UNIQUE INDEX k4 ON public.p4 USING btree (a)"]
    );
}

#[test]
fn create_table_settles_its_keys_as_postgresql_does() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create table m1 (a int primary key, unique (a))",
        "create table m3 (a int, b int, unique (a, b), unique (b, a), unique (a, b))",
        "create table m4 (a int, constraint x unique (a), constraint y unique (a))",
        "create table m5 (a int, unique (a), unique (a) deferrable)",
        "create table m7 (a int, constraint z unique (a), primary key (a))",
        "create table w (a int, unique (a), unique (a), primary key (a))",
        "alter table w add unique (a)",
        "alter table w add unique (a)",
        "insert into m1 values (1)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(keys(&mut s, "m1"), ["m1_pkey:p"]);
    assert_eq!(keys(&mut s, "m3"), ["m3_a_b_key:u", "m3_b_a_key:u"]);
    assert_eq!(keys(&mut s, "m4"), ["x:u"]);
    assert_eq!(keys(&mut s, "m5"), ["m5_a_key1:u", "m5_a_key:u"]);
    assert_eq!(keys(&mut s, "m7"), ["z:p"]);
    assert_eq!(keys(&mut s, "w"), ["w_a_key1:u", "w_a_key:u", "w_pkey:p"]);
    assert_eq!(
        err_detail(&mut s, "insert into m1 values (1)").0,
        "23505 duplicate key value violates unique constraint \"m1_pkey\""
    );
}

#[test]
fn a_second_mysql_key_is_named_as_mysql_names_it() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    for sql in [
        "create table t (id int, s varchar(20), n int)",
        "alter table t add unique (s)",
        "alter table t add unique (s)",
        "alter table t add unique key (s, n)",
        "alter table t add unique (n)",
        "alter table t add index (n)",
        "create table p (a int primary key, unique (a))",
    ] {
        exec_ok(&mut s, sql);
    }
    let count = |s: &mut std::net::TcpStream, table: &str, key: &str| {
        query_scalar(
            s,
            &format!(
                "select count(*) from information_schema.statistics \
                 where table_name = '{table}' and index_name = '{key}'"
            ),
        )
    };
    for (key, parts) in [
        ("s", "1"),
        ("s_2", "1"),
        ("s_3", "2"),
        ("n", "1"),
        ("n_2", "1"),
    ] {
        assert_eq!(count(&mut s, "t", key), parts, "{key}");
    }
    assert_eq!(count(&mut s, "p", "PRIMARY"), "1");
}
