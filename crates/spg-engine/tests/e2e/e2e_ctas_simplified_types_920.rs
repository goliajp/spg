//! CREATE TABLE AS and SELECT INTO simplify their query before it runs,
//! as PostgreSQL 18.6 plans it, so a CASE a constant decides or a COALESCE
//! with NULL constants keeps the length and precision of the column it
//! reduces to; a materialized view and a set operation are typed as
//! written. A text comparison is decided by the database's collation.
//! Expected types are PostgreSQL 18.6's.

use spg_engine::{Engine, QueryResult};

fn rows(e: &mut Engine, sql: &str) -> Vec<String> {
    match e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"))
    {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| {
                r.values
                    .iter()
                    .map(spg_engine::eval::value_to_text)
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn types(e: &mut Engine, rel: &str) -> Vec<String> {
    rows(
        e,
        &format!(
            "SELECT attname, format_type(atttypid, atttypmod) FROM pg_attribute \
             WHERE attrelid = '{rel}'::regclass AND attnum > 0 ORDER BY attnum"
        ),
    )
}

fn seeded() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE src (a varchar(4), e char(3), n numeric(5,2), t timestamp(2))",
        "INSERT INTO src VALUES ('ab', 'x', 1.5, '2024-01-01 10:00:00.12'), (NULL, 'y', NULL, NULL)",
    ] {
        rows(&mut e, sql);
    }
    e
}

#[test]
fn a_constant_decided_case_keeps_the_column_type() {
    let mut e = seeded();
    rows(
        &mut e,
        "CREATE TABLE x1 AS SELECT case when true then a else null end c1, \
         case when true then e else 'q' end c2, case when false then null else n end c3, \
         coalesce(a, null) c4, case when 1 = 1 then t end c5, \
         case when null then 'q' when 2 < 1 then a when a = 'z' then a when true then a end c6, \
         case when 'a' = 'a' then a end c7, coalesce(null, case when true then n end, null) c8, \
         case when true then case when true then a end end c9 \
         FROM src",
    );
    assert_eq!(
        types(&mut e, "x1"),
        [
            "c1|character varying(4)",
            "c2|character(3)",
            "c3|numeric(5,2)",
            "c4|character varying(4)",
            "c5|timestamp(2) without time zone",
            "c6|character varying(4)",
            "c7|character varying(4)",
            "c8|numeric(5,2)",
            "c9|character varying(4)",
        ]
    );
    assert_eq!(
        rows(
            &mut e,
            "SELECT c1, c3, c6, c8 FROM x1 ORDER BY c1 NULLS LAST"
        ),
        ["ab|1.50|ab|1.50", "NULL|NULL|NULL|NULL"]
    );
    // an unaliased item keeps the name it had
    rows(
        &mut e,
        "SELECT case when true then a else null end INTO x2 FROM src",
    );
    assert_eq!(types(&mut e, "x2"), ["case|character varying(4)"]);
}

#[test]
fn what_postgresql_types_as_written_is_not_simplified() {
    let mut e = seeded();
    for sql in [
        "CREATE TABLE x3 AS SELECT case when false then e end q, coalesce(null, null) r, \
         case when true then null else n end k FROM src",
        "CREATE MATERIALIZED VIEW mv1 AS SELECT case when true then a else null end c1 FROM src",
        "CREATE TABLE x4 AS SELECT case when true then a end u FROM src UNION ALL SELECT a FROM src",
    ] {
        rows(&mut e, sql);
    }
    assert_eq!(types(&mut e, "x3"), ["q|bpchar", "r|text", "k|numeric"]);
    assert_eq!(types(&mut e, "mv1"), ["c1|character varying"]);
    assert_eq!(types(&mut e, "x4"), ["u|character varying"]);
}

#[test]
fn mysql_text_equality_is_left_to_the_query() {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "CREATE TABLE src (a varchar(4))",
        "INSERT INTO src VALUES ('ab')",
        "CREATE TABLE x7 AS SELECT CASE WHEN 'a' = 'A' THEN a ELSE 'no' END v FROM src",
    ] {
        rows(&mut e, sql);
    }
    assert_eq!(rows(&mut e, "SELECT v FROM x7"), ["ab"]);
}

#[test]
fn a_text_comparison_is_decided_by_the_database_collation() {
    for (collation, want) in [
        ("en_US.utf8", "w|character varying(4)"),
        ("C", "w|character varying"),
    ] {
        let mut e = Engine::new();
        e.set_database_collation(collation).unwrap();
        for sql in [
            "CREATE TABLE src (a varchar(4))",
            "CREATE TABLE x5 AS SELECT case when 'a' < 'B' then a end w FROM src",
        ] {
            rows(&mut e, sql);
        }
        assert_eq!(types(&mut e, "x5"), [want], "{collation}");
    }
}
