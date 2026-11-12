//! MySQL 9 names a result column by the statement's spelling only for a
//! table's column; a view's, a derived table's, a WITH query's and
//! information_schema's keep the name their source gave them, and a view
//! keeps its columns as written. SPG folded a view's names to lower case
//! (`Def` stored as `def`) and named every column by the statement, so
//! `select def from v` answered `def`, `select x from (select a as X …)`
//! `x`, and `select table_name from information_schema.tables` `table_name`.
//! Expected names are MySQL 9's.

use spg_engine::{Engine, QueryResult};

fn names(e: &mut Engine, sql: &str) -> Vec<String> {
    let QueryResult::Rows { columns, .. } = e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x}"))
    else {
        panic!("{sql}: no rows");
    };
    columns.into_iter().map(|c| c.name).collect()
}

#[test]
fn a_source_other_than_a_table_names_its_columns() {
    let mut e = Engine::new();
    e.set_mysql_dialect(true);
    for sql in [
        "create table t (Abc int, nm int)",
        "insert into t values (1, 2)",
        "create view v as select Abc as Def, nm as Nm from t",
        "create view uv (Xa, yB) as select Abc, nm from t",
    ] {
        e.execute(sql).unwrap();
    }
    for (sql, want) in [
        ("select abc, NM from t", &["abc", "NM"][..]),
        ("select * from t", &["Abc", "nm"]),
        ("select t.ABC from t", &["ABC"]),
        ("select Abc as Def from t", &["Def"]),
        ("select def from v", &["Def"]),
        ("select DEF, nm from v", &["Def", "Nm"]),
        ("select * from v", &["Def", "Nm"]),
        ("select * from uv", &["Xa", "yB"]),
        ("select xa from uv", &["Xa"]),
        ("select ABC from (select abc from t) d", &["abc"]),
        ("select x from (select Abc as X from t) d", &["X"]),
        ("select d.NM from (select nm from t) d", &["nm"]),
        ("with c as (select Abc as Q from t) select q from c", &["Q"]),
        (
            "select table_name, TABLE_SCHEMA from information_schema.tables where table_name = 't'",
            &["TABLE_NAME", "TABLE_SCHEMA"],
        ),
    ] {
        assert_eq!(names(&mut e, sql), want, "{sql}");
    }
    let stored = "select column_name from information_schema.columns \
                  where table_name in ('v', 'uv') order by table_name, ordinal_position";
    let QueryResult::Rows { rows, .. } = e.execute(stored).unwrap() else {
        panic!("no rows");
    };
    let got: Vec<String> = rows.iter().map(|r| format!("{:?}", r.values[0])).collect();
    assert_eq!(
        got,
        [
            "Text(\"Xa\")",
            "Text(\"yB\")",
            "Text(\"Def\")",
            "Text(\"Nm\")"
        ]
    );
}
