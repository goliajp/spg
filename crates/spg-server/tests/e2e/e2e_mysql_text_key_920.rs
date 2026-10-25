//! 9.2.0 — under MySQL a TEXT column is no key part without a prefix
//! length, as MySQL 9.7.2 refuses it: `ERROR 1170 (42000) BLOB/TEXT column
//! 'b' used in key specification without a key length`, in CREATE TABLE,
//! ALTER TABLE and CREATE INDEX alike. SPG built the index. An ENUM or a
//! SET column, a prefixed TEXT part and an expression over TEXT are keys.

use crate::e2e_mysqlwire_query::{auth_open_mode, err_of, exec_ok, query_rows, spawn};

#[test]
fn a_whole_text_column_is_no_mysql_key_part() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(
        &mut s,
        "create table t4 (id int, b text, e enum('x','y'), st set('p','q'), m mediumtext, \
         key (e), key (st), key (b(5)))",
    );
    for (sql, column) in [
        ("create table t1 (id int, b text, key (b))", "b"),
        ("create table t2 (id int, b text unique)", "b"),
        ("create table t3 (b text primary key)", "b"),
        ("alter table t4 add unique (b)", "b"),
        ("alter table t4 add index (m)", "m"),
        ("alter table t4 add primary key (m)", "m"),
        ("create index i1 on t4 (id, b)", "b"),
    ] {
        assert_eq!(
            err_of(&mut s, sql),
            (
                1170,
                "42000".into(),
                format!(
                    "BLOB/TEXT column '{column}' used in key specification without a key length"
                )
            ),
            "{sql}"
        );
    }
    exec_ok(&mut s, "create index i2 on t4 ((left(b, 3)))");
    exec_ok(&mut s, "alter table t4 add index (m(4))");
    let mut keys: Vec<(String, Option<String>)> = query_rows(&mut s, "show index from t4")
        .into_iter()
        .map(|r| (r[2].clone().unwrap(), r[7].clone()))
        .collect();
    keys.sort();
    let named = |k: &str, sub: Option<&str>| (String::from(k), sub.map(String::from));
    assert_eq!(
        keys,
        [
            named("b", Some("5")),
            named("e", None),
            named("i2", None),
            named("m", Some("4")),
            named("st", None),
        ]
    );
}
