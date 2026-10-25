//! 9.2.0 — what MySQL 9.7.2 reports about keys, reported alike: a
//! duplicate INSERT or UPDATE quotes the new row's value as written
//! (`Duplicate entry 'X'` where 'x' is stored), SHOW CREATE TABLE prints
//! the PRIMARY KEY first, SHOW INDEX counts each prefix's distinct values
//! as its Cardinality, and ANALYZE TABLE names the table with its
//! database. SPG quoted the folded key, printed the PRIMARY KEY after
//! the UNIQUE KEYs, reported Cardinality 0, and named the table alone.

use crate::e2e_mysqlwire_query::{auth_open_mode, err_of, exec_ok, query_rows, spawn};

#[test]
fn mysql_reports_keys_as_mysql_does() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    for sql in [
        "create table a (id int, s varchar(10), n int, unique (s))",
        "insert into a values (1, 'x', 1)",
        "create unique index an on a (n, s)",
        "insert into a values (5, 'q', 1)",
        "create table b (id int primary key, s varchar(10))",
        "create unique index bs on b (s)",
        "insert into b values (1, 'Abc'), (3, 'q')",
    ] {
        exec_ok(&mut s, sql);
    }
    for (sql, entry, key) in [
        ("insert into a values (2, 'X', 1)", "X", "a.s"),
        ("insert into a values (3, 'y', 1), (4, 'Y', 1)", "Y", "a.s"),
        ("update a set s = 'Q' where id = 1", "Q", "a.s"),
        ("insert into b values (2, 'aBC')", "aBC", "b.bs"),
        ("update b set s = 'ABC' where id = 3", "ABC", "b.bs"),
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
    exec_ok(
        &mut s,
        "create table t1 (Abc int, Def varchar(10), g int, unique (Def), primary key (Abc))",
    );
    exec_ok(&mut s, "insert into t1 values (1, 'x', 1), (2, 'y', 1)");
    let ddl = query_rows(&mut s, "show create table t1")[0][1]
        .clone()
        .unwrap();
    assert!(ddl.find("PRIMARY KEY") < ddl.find("UNIQUE KEY"), "{ddl}");
    let cardinality: Vec<String> = query_rows(&mut s, "show index from t1")
        .into_iter()
        .map(|r| format!("{}:{}", r[2].clone().unwrap(), r[6].clone().unwrap()))
        .collect();
    assert_eq!(cardinality, ["PRIMARY:2", "Def:2"]);
    assert_eq!(
        query_rows(&mut s, "analyze table t1")[0][0].as_deref(),
        Some("spg.t1")
    );
}
