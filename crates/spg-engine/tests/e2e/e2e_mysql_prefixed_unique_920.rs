//! 9.2.0 — MySQL's table-level `UNIQUE (a(2))`, a prefixed UNIQUE key
//! over several columns, and `ALTER TABLE … ADD UNIQUE (a(2), b)` refuse
//! rows that share the key's prefix, as MySQL 9.7 does. SPG refused the
//! first and third as syntax errors and the second as unsupported. SHOW
//! CREATE TABLE lists every column of a multi-column index (SPG printed
//! the first alone).

use spg_engine::{Engine, QueryResult};

fn my() -> Engine {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    e
}

fn text(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap() {
        QueryResult::Rows { rows, .. } => (rows.iter())
            .map(|r| {
                (r.values.iter())
                    .map(spg_engine::eval::value_to_text)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect::<Vec<_>>()
            .join(", "),
        other => panic!("{other:?}"),
    }
}

fn refused(e: &mut Engine, sql: &str, entry: &str) {
    let err = e.execute(sql).unwrap_err().to_string();
    assert!(
        err.contains(&format!("Duplicate entry '{entry}'")),
        "{sql}: {err}"
    );
}

#[test]
fn a_prefixed_unique_key_refuses_a_shared_prefix() {
    let mut e = my();
    for sql in [
        "create table k1 (a varchar(10), b int, unique (a(2)))",
        "create table k3 (a varchar(10), b int, unique key uk3 (a(2), b))",
        "create table k5 (a varchar(10), b int)",
        "alter table k5 add unique (a(2), b)",
        "create table k6 (a varchar(10), b int, constraint c6 unique (b, a(3)))",
        "insert into k1 values ('abX', 1)",
        "insert into k3 values ('abX', 1), ('abY', 2)",
        "insert into k5 values ('abX', 1)",
        "insert into k6 values ('abcX', 1)",
    ] {
        e.execute(sql).unwrap();
    }
    refused(&mut e, "insert into k1 values ('abY', 2)", "ab");
    refused(&mut e, "insert into k3 values ('abZ', 1)", "ab-1");
    refused(&mut e, "insert into k5 values ('abY', 1)", "ab-1");
    refused(&mut e, "insert into k6 values ('abcY', 1)", "1-abc");
    e.execute("insert into k6 values ('abcZ', 1) on duplicate key update b = 9")
        .unwrap();
    assert_eq!(text(&mut e, "select a, b from k6"), "abcX 9");
    let ddl = text(&mut e, "show create table k1");
    assert!(ddl.contains("UNIQUE KEY `a` (`a`(2))"), "{ddl}");
    assert_eq!(
        text(
            &mut e,
            "select index_name, seq_in_index, column_name, non_unique \
             from information_schema.statistics where table_name = 'k5' order by 2"
        ),
        "a 1 a 0, a 2 b 0"
    );
}

#[test]
fn show_create_table_lists_every_key_column() {
    let mut e = my();
    for sql in [
        "create table m1 (a varchar(10), b int)",
        "create unique index u1 on m1 (a, b)",
        "create index i3 on m1 (b, a)",
    ] {
        e.execute(sql).unwrap();
    }
    let ddl = text(&mut e, "show create table m1");
    assert!(ddl.contains("UNIQUE KEY `u1` (`a`,`b`)"), "{ddl}");
    assert!(ddl.contains("KEY `i3` (`b`,`a`)"), "{ddl}");
}
