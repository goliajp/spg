//! 9.2.0 — a MySQL key part's `DESC` is kept wherever a key is declared:
//! an inline `KEY`, an inline or table-level `UNIQUE`, and `ALTER TABLE …
//! ADD KEY / UNIQUE`; SHOW CREATE TABLE writes it and
//! `information_schema.statistics` reports `D`, as MySQL 9.7 does. The
//! parser skipped it in CREATE TABLE and refused it in a table-level
//! UNIQUE list.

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
fn a_key_parts_desc_is_kept() {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "create table d1 (a int, b varchar(10), key k1 (a desc, b(3)), unique key u1 (b desc), \
         unique (a desc, b))",
        "create table d2 (a int, b int)",
        "alter table d2 add key k2 (a desc)",
        "alter table d2 add unique (b desc, a)",
        "alter table d2 add key k3 (b asc, a desc)",
        "create table d3 (a int, b int, key k4 (a, b desc))",
    ] {
        e.execute(sql).unwrap();
    }
    for (t, keys) in [
        (
            "d1",
            [
                "UNIQUE KEY `u1` (`b` DESC)",
                "UNIQUE KEY `a` (`a` DESC,`b`)",
                "KEY `k1` (`a` DESC,`b`(3))",
            ]
            .as_slice(),
        ),
        (
            "d2",
            &[
                "UNIQUE KEY `b` (`b` DESC,`a`)",
                "KEY `k2` (`a` DESC)",
                "KEY `k3` (`b`,`a` DESC)",
            ],
        ),
    ] {
        let ddl = text(&mut e, &format!("show create table {t}"));
        for k in keys {
            assert!(ddl.contains(k), "{k} in {ddl}");
        }
        assert_eq!(
            ddl.matches("UNIQUE KEY").count(),
            if t == "d1" { 2 } else { 1 },
            "{ddl}"
        );
    }
    assert_eq!(
        text(
            &mut e,
            "select table_name, index_name, seq_in_index, column_name, collation \
             from information_schema.statistics where table_name in ('d1', 'd2') order by 1, 2, 3"
        ),
        "d1 a 1 a D, d1 a 2 b A, d1 k1 1 a D, d1 k1 2 b A, d1 u1 1 b D, \
         d2 b 1 b D, d2 b 2 a A, d2 k2 1 a D, d2 k3 1 b A, d2 k3 2 a D"
    );
    let ddl = text(&mut e, "show create table d3");
    assert!(ddl.contains("KEY `k4` (`a`,`b` DESC)"), "{ddl}");
    e.execute("insert into d1 values (1, 'x')").unwrap();
    let err = e
        .execute("insert into d1 values (2, 'x')")
        .unwrap_err()
        .to_string();
    assert!(err.contains("Duplicate entry 'x' for key 'd1.u1'"), "{err}");
}
