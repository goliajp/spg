//! 9.2.0 — each key part of a MySQL index keeps its own prefix length and
//! order, `KEY k (b, a(3))`, `UNIQUE (b, s(4) DESC)`: SHOW CREATE TABLE,
//! SHOW INDEX and `information_schema.statistics` report them as MySQL 9.7
//! does, and `ALTER TABLE … ADD KEY` over several columns builds them all.
//! SPG kept a prefix on the first part alone, wrote no DESC after it, and
//! ALTER TABLE built the first column only.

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

fn engine() -> Engine {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "create table p1 (a varchar(10), b int, s varchar(20))",
        "create index i1 on p1 (b, a(3))",
        "create unique index u1 on p1 (b, s(4) desc)",
        "create table p2 (a varchar(10), b int, key k2 (b, a(3)), unique key u2 (b, a(2)))",
        "create table p3 (a varchar(10), b int)",
        "alter table p3 add key k3 (b, a(4))",
    ] {
        e.execute(sql).unwrap();
    }
    e
}

#[test]
fn show_create_table_writes_each_parts_prefix_and_order() {
    let mut e = engine();
    for (t, keys) in [
        (
            "p1",
            ["UNIQUE KEY `u1` (`b`,`s`(4) DESC)", "KEY `i1` (`b`,`a`(3))"].as_slice(),
        ),
        (
            "p2",
            &["UNIQUE KEY `u2` (`b`,`a`(2))", "KEY `k2` (`b`,`a`(3))"],
        ),
        ("p3", &["KEY `k3` (`b`,`a`(4))"]),
    ] {
        let ddl = text(&mut e, &format!("show create table {t}"));
        for k in keys {
            assert!(ddl.contains(k), "{k} in {ddl}");
        }
    }
}

#[test]
fn statistics_and_show_index_report_each_parts_prefix() {
    let mut e = engine();
    assert_eq!(
        text(
            &mut e,
            "select table_name, index_name, seq_in_index, column_name, sub_part \
             from information_schema.statistics where table_name in ('p2', 'p3') order by 1, 2, 3"
        ),
        "p2 k2 1 b NULL, p2 k2 2 a 3, p2 u2 1 b NULL, p2 u2 2 a 2, p3 k3 1 b NULL, p3 k3 2 a 4"
    );
    let shown = text(&mut e, "show index from p1");
    assert!(shown.contains("p1 0 u1 2 s D 0 4"), "{shown}");
}

#[test]
fn a_copy_and_a_rebuilt_table_keep_each_parts_prefix() {
    let mut e = engine();
    for sql in [
        "create table q like p2",
        "alter table p2 add column z int",
        "alter table p2 drop column z",
    ] {
        e.execute(sql).unwrap();
    }
    for t in ["q", "p2"] {
        let ddl = text(&mut e, &format!("show create table {t}"));
        for k in ["UNIQUE KEY `u2` (`b`,`a`(2))", "KEY `k2` (`b`,`a`(3))"] {
            assert!(ddl.contains(k), "{k} in {ddl}");
        }
    }
}
