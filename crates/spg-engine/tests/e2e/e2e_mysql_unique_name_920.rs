//! 9.2.0 — MySQL's `UNIQUE [INDEX | KEY] name (cols)`, in CREATE TABLE and
//! ALTER TABLE … ADD, names the key; after `CONSTRAINT c` the index name
//! wins, as MySQL 9.7 names it. SPG refused `UNIQUE name (…)` as a syntax
//! error.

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
fn a_unique_key_takes_the_name_written() {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "create table t (a int, b int, c int, d int, e int, unique ua (a))",
        "alter table t add unique ub (b)",
        "alter table t add unique index uc (c)",
        "alter table t add unique key (d)",
        "alter table t add constraint ce unique ue (e)",
        "alter table t add index (a), add unique uf (a, b)",
        "insert into t values (1, 1, 1, 1, 1)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    assert_eq!(
        text(
            &mut e,
            "select index_name, column_name from information_schema.statistics \
             where table_name = 't' order by 1, 2"
        ),
        "a a, d d, ua a, ub b, uc c, ue e, uf a, uf b"
    );
    let err = e
        .execute("insert into t values (2, 1, 2, 2, 2)")
        .unwrap_err()
        .to_string();
    assert!(err.contains("Duplicate entry '1' for key 't.ub'"), "{err}");
    for sql in [
        "create table t2 (a int, b int, constraint ch unique index uh (b))",
        "alter table t2 add constraint cg unique key ug (a, b)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    assert_eq!(
        text(
            &mut e,
            "select index_name, column_name from information_schema.statistics \
             where table_name = 't2' order by 1, 2"
        ),
        "ug a, ug b, uh b"
    );
}
