//! 9.2.0 — a MySQL foreign key gets an index of its own when no index of
//! its table begins with the key's columns, as MySQL 9.7 builds one: named
//! by `FOREIGN KEY name (…)`, else by the constraint, else after its first
//! column; in CREATE TABLE and ALTER TABLE alike; kept when the foreign key
//! is dropped. SPG built none, and refused `FOREIGN KEY name (…)`.

use spg_engine::{Engine, QueryResult};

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

#[test]
fn a_foreign_key_gets_an_index_when_none_leads_with_it() {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "create table p (id int primary key, k int, unique key uk (id, k))",
        "create table c1 (a int, foreign key (a) references p (id))",
        "create table c2 (a int, constraint f2 foreign key (a) references p (id))",
        "create table c3 (a int, b int, key kab (a, b), foreign key (a) references p (id))",
        "create table c4 (a int, b int, key kb (b), foreign key (a) references p (id))",
        "create table c5 (a int, b int, foreign key (a, b) references p (id, k))",
        "create table c6 (a int, foreign key fx (a) references p (id))",
        "create table c7 (a int)",
        "alter table c7 add foreign key (a) references p (id)",
        "create table c8 (a int, b int, constraint f8 foreign key (b, a) references p (id, k))",
        "create table c9 (a int primary key, foreign key (a) references p (id))",
        "alter table c2 drop foreign key f2",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    assert_eq!(
        text(
            &mut e,
            "select table_name, index_name, seq_in_index, column_name \
             from information_schema.statistics where table_name like 'c%' order by 1, 2, 3"
        ),
        "c1 a 1 a, c2 f2 1 a, c3 kab 1 a, c3 kab 2 b, c4 a 1 a, c4 kb 1 b, c5 a 1 a, c5 a 2 b, \
         c6 fx 1 a, c7 a 1 a, c8 f8 1 b, c8 f8 2 a, c9 PRIMARY 1 a"
    );
}

#[test]
fn a_composite_unique_key_serves_a_foreign_key() {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "create table p (id int primary key, k int, unique key uk (id, k))",
        "create table d1 (a int, b int)",
        "alter table d1 add unique (a, b)",
        "alter table d1 add foreign key (a, b) references p (id, k)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    assert_eq!(
        text(
            &mut e,
            "select index_name, seq_in_index, column_name from information_schema.statistics \
             where table_name = 'd1' order by 1, 2"
        ),
        "a 1 a, a 2 b"
    );
}
