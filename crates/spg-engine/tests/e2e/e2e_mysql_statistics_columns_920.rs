//! 9.2.0 — MySQL's `information_schema.statistics` has MySQL 9.7's
//! eighteen columns with SHOW INDEX's values; SPG had seven, so
//! `WHERE table_schema = …` failed with an unknown column. A prefixed key
//! part counts its distinct prefixes in CARDINALITY, as MySQL does (SPG
//! counted 0).

use spg_engine::{Engine, QueryResult};

fn text(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap() {
        QueryResult::Rows { rows, .. } => (rows.iter())
            .map(|r| {
                (r.values.iter())
                    .map(spg_engine::eval::value_to_text)
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect::<Vec<_>>()
            .join(", "),
        other => panic!("{other:?}"),
    }
}

#[test]
fn statistics_has_mysqls_columns() {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "create database st",
        "use st",
        "create table t2 (x int, y int, z varchar(20), primary key (x, y), unique (z(4)))",
        "insert into t2 values (1, 1, 'aaaa1'), (1, 2, 'bbbb'), (2, 1, 'cccc')",
    ] {
        e.execute(sql).unwrap();
    }
    let db = text(&mut e, "select database()");
    assert_eq!(
        text(
            &mut e,
            &format!(
                "select * from information_schema.statistics where table_schema = '{db}' \
                 and table_name = 't2' order by index_name, seq_in_index"
            )
        ),
        format!(
            "def|{db}|t2|0|{db}|PRIMARY|1|x|A|2|NULL|NULL||BTREE|||YES|NULL, \
             def|{db}|t2|0|{db}|PRIMARY|2|y|A|3|NULL|NULL||BTREE|||YES|NULL, \
             def|{db}|t2|0|{db}|z|1|z|A|3|4|NULL|YES|BTREE|||YES|NULL"
        )
    );
}

#[test]
fn a_prefixed_part_counts_its_distinct_prefixes() {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "create table t3 (z varchar(10), key kz (z(2)))",
        "insert into t3 values ('ab1'), ('ab2'), ('cd')",
    ] {
        e.execute(sql).unwrap();
    }
    assert_eq!(
        text(
            &mut e,
            "select index_name, cardinality, sub_part from information_schema.statistics \
             where table_name = 't3'"
        ),
        "kz|2|2"
    );
}
