//! 9.2.0 — under MySQL `create index i on t (s(5))` indexes a column
//! prefix, as MySQL 9.7.2 does: SPG took `s(5)` for a call of a function
//! `s`. A UNIQUE prefix index refuses rows that share the prefix, a
//! prefix as long as the column is no prefix, and the refusals carry
//! MySQL's numbers and words; the prefix survives a restart and is
//! copied by CREATE TABLE … LIKE.

use std::path::Path;

use crate::common;
use crate::e2e_mysqlwire_query::{auth_open_mode, err_of, exec_ok, query_scalar};

fn start(db: &Path) -> (common::ChildGuard, String) {
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(db)
        .with_mysqlwire()
        .spawn();
    (common::ChildGuard(child), addrs.mysqlwire.unwrap())
}

fn sub_part(s: &mut std::net::TcpStream, index: &str) -> String {
    query_scalar(
        s,
        &format!(
            "select coalesce(sub_part, -1) from information_schema.statistics \
             where table_name = 't' and index_name = '{index}'"
        ),
    )
}

#[test]
fn a_mysql_column_prefix_is_indexed() {
    let dir = crate::e2e_pg_extended::unique_tmpdir();
    let db = dir.join("spg.db");
    let (guard, addr) = start(&db);
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "create table t (id int, s varchar(20), b text)");
    exec_ok(
        &mut s,
        "insert into t values (1, 'abcdef', 'x'), (2, 'abcxyz', 'y')",
    );
    exec_ok(&mut s, "create index i3 on t (s(5))");
    exec_ok(&mut s, "create index i7 on t (s(20))");
    exec_ok(&mut s, "create index j5 on t (b(10))");
    assert_eq!(sub_part(&mut s, "i3"), "5");
    assert_eq!(sub_part(&mut s, "i7"), "-1");
    assert_eq!(sub_part(&mut s, "j5"), "10");
    exec_ok(&mut s, "create table c like t");
    let copied = query_scalar(
        &mut s,
        "select sub_part from information_schema.statistics \
         where table_name = 'c' and index_name = 'i3'",
    );
    assert_eq!(copied, "5");
    let (errno, _, msg) = err_of(&mut s, "create unique index u1 on t (s(3))");
    assert_eq!(errno, 1062, "{msg}");
    exec_ok(&mut s, "create unique index u2 on t (s(4))");
    assert_eq!(
        err_of(&mut s, "insert into t values (3, 'abcdzz', 'z')").0,
        1062
    );
    exec_ok(&mut s, "insert into t values (4, 'abce', 'z')");
    let incorrect = "Incorrect prefix key; the used key part isn't a string, the used length \
                     is longer than the key part, or the storage engine doesn't support unique \
                     prefix keys";
    for (sql, errno, state, words) in [
        (
            "create index k1 on t (s(0))",
            1391,
            "HY000",
            "Key part 's' length cannot be 0",
        ),
        ("create index k2 on t (id(3))", 1089, "HY000", incorrect),
        ("create index k3 on t (s(30))", 1089, "HY000", incorrect),
        (
            "create index k4 on t (nosuch(3))",
            1072,
            "42000",
            "Key column 'nosuch' doesn't exist in table",
        ),
    ] {
        assert_eq!(
            err_of(&mut s, sql),
            (errno, state.into(), words.into()),
            "{sql}"
        );
    }
    assert_eq!(
        query_scalar(&mut s, "select id from t where s = 'abcdef'"),
        "1"
    );
    drop(s);
    drop(guard);
    let (_guard, addr) = start(&db);
    let mut s = auth_open_mode(&addr);
    assert_eq!(sub_part(&mut s, "i3"), "5");
    assert_eq!(
        err_of(&mut s, "insert into t values (5, 'abcdqq', 'z')").0,
        1062
    );
    assert_eq!(
        query_scalar(&mut s, "select id from t where s = 'abcdef'"),
        "1"
    );
}
