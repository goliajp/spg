//! 9.2.0 — `information_schema.columns` has PostgreSQL 18.6's 44 columns.
//!
//! It had 20, in another order, while its own rows in the view listed
//! the 44: `SELECT domain_name FROM information_schema.columns` said the
//! column did not exist, and `SELECT *` read by position got the wrong
//! values. Values measured against PG 18.6 for the same table.

use spg_engine::{Engine, QueryResult};

fn rows(e: &mut Engine, sql: &str) -> Vec<String> {
    match e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x:?}")) {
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
        other => panic!("{sql}: {other:?}"),
    }
}

#[test]
fn the_view_has_postgres_columns_and_values() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TYPE mood AS ENUM ('a')",
        "CREATE DOMAIN pos AS int CHECK (VALUE > 0)",
        "CREATE TABLE t (d varchar(10), e text COLLATE \"C\", j mood, k pos, m bool NOT NULL)",
    ] {
        e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x:?}"));
    }
    let listed = rows(
        &mut e,
        "SELECT count(*) FROM information_schema.columns \
         WHERE table_schema = 'information_schema' AND table_name = 'columns'",
    );
    assert_eq!(listed, ["44"]);
    let QueryResult::Rows { columns, .. } = e
        .execute("SELECT * FROM information_schema.columns LIMIT 0")
        .unwrap()
    else {
        panic!("rows");
    };
    assert_eq!(columns.len(), 44);
    assert_eq!(columns[25].name, "udt_catalog");
    assert_eq!(
        rows(
            &mut e,
            "SELECT column_name, data_type, character_octet_length, collation_schema, \
             collation_name, domain_schema, domain_name, udt_schema, udt_name, dtd_identifier, \
             is_self_referencing, identity_cycle \
             FROM information_schema.columns WHERE table_name = 't' ORDER BY ordinal_position"
        ),
        [
            "d|character varying|40|NULL|NULL|NULL|NULL|pg_catalog|varchar|1|NO|NO",
            "e|text|1073741824|pg_catalog|C|NULL|NULL|pg_catalog|text|2|NO|NO",
            "j|USER-DEFINED|NULL|NULL|NULL|NULL|NULL|public|mood|3|NO|NO",
            "k|integer|NULL|NULL|NULL|public|pos|pg_catalog|int4|4|NO|NO",
            "m|boolean|NULL|NULL|NULL|NULL|NULL|pg_catalog|bool|5|NO|NO",
        ]
    );
}
