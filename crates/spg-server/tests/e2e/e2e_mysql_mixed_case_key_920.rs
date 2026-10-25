//! 9.2.0 — under MySQL a key names its columns whatever their case, as
//! MySQL 9.7.2 takes it: over a column declared `Abc`, `KEY (abc)`,
//! `UNIQUE (ABC)`, `PRIMARY KEY (aBc)`, `CREATE INDEX … (Abc)` and `ALTER
//! TABLE … ADD INDEX (abc)` are all keys on `Abc`. SPG refused every one of
//! them, 9.1.0 alike: `column "abc" does not exist`.

use crate::e2e_mysqlwire_query::{auth_open_mode, err_of, exec_ok, query_rows, spawn};

#[test]
fn a_mysql_key_names_its_columns_in_any_case() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    for sql in [
        "create table t1 (Abc int, Def varchar(10), key k (abc), unique (DEF), primary key (aBc))",
        "create table t6 (Abc int)",
        "create index k6 on t6 (Abc)",
        "alter table t6 add unique (ABC)",
        "alter table t6 add index (abc)",
        "insert into t1 values (1, 'x')",
    ] {
        exec_ok(&mut s, sql);
    }
    assert_eq!(err_of(&mut s, "insert into t1 values (2, 'X')").0, 1062);
    assert_eq!(err_of(&mut s, "insert into t1 values (1, 'y')").0, 1062);
    let keys = |s: &mut std::net::TcpStream, table: &str| -> Vec<String> {
        query_rows(s, &format!("show index from {table}"))
            .into_iter()
            .map(|r| format!("{}:{}", r[2].clone().unwrap(), r[4].clone().unwrap()))
            .collect()
    };
    assert_eq!(keys(&mut s, "t1"), ["PRIMARY:Abc", "Def:Def", "k:Abc"]);
    assert_eq!(keys(&mut s, "t6"), ["Abc:Abc", "k6:Abc", "Abc_2:Abc"]);
}
