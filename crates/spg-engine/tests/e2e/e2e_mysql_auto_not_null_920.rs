//! 9.2.0 — a MySQL AUTO_INCREMENT column is NOT NULL even when it is not
//! the primary key, and even when it is declared NULL, as MySQL 9.7 makes
//! it (CREATE TABLE and ALTER TABLE … MODIFY alike); an explicit NULL
//! still asks for the next value. SPG left such a column nullable.

use spg_engine::{Engine, QueryResult};

fn rows(e: &mut Engine, sql: &str) -> String {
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
fn an_auto_increment_column_is_not_null() {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "create table g1 (id bigint auto_increment, u int, key(id))",
        "create table g2 (id int null auto_increment, key(id))",
        "create table g3 (id int, key(id))",
        "alter table g3 modify id int auto_increment",
        "insert into g1 (id, u) values (null, 1)",
    ] {
        e.execute(sql).unwrap();
    }
    assert_eq!(
        rows(
            &mut e,
            "select table_name, column_name, is_nullable from information_schema.columns \
             where table_name in ('g1', 'g2', 'g3') order by 1, 2"
        ),
        "g1 id NO, g1 u YES, g2 id NO, g3 id NO"
    );
    assert_eq!(rows(&mut e, "select id, u from g1"), "1 1");
    let ddl = rows(&mut e, "show create table g2");
    assert!(ddl.contains("`id` int NOT NULL AUTO_INCREMENT,"), "{ddl}");
}
