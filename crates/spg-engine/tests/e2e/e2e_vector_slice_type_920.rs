//! 9.2.0 — a slice of a catalog vector, `proargtypes[0:0]`, is an ordinary
//! array, `oid[]` of an oidvector, as PostgreSQL 18.6 types it. SPG gave
//! the oidvector's slice as `bigint[]`, to `pg_typeof` and to a client.

use spg_engine::{Engine, QueryResult};
use spg_storage::{DataType, Value};

fn first(e: &mut Engine, sql: &str) -> (DataType, Value<'static>) {
    let Ok(QueryResult::Rows { columns, rows }) = e.execute(sql) else {
        panic!("{sql}");
    };
    (columns[0].ty, rows[0].values[0].clone().into_owned())
}

#[test]
fn a_vector_slice_is_an_ordinary_array() {
    let mut e = Engine::new();
    for (sql, want) in [
        (
            "select pg_typeof(proargtypes[0:0]) from pg_proc where proname = 'abs' limit 1",
            "oid[]",
        ),
        ("select pg_typeof(('1 2'::oidvector)[0:0])", "oid[]"),
        ("select pg_typeof(('1 2'::int2vector)[0:0])", "smallint[]"),
        ("select pg_typeof(('1 2'::oidvector)[0])", "oid"),
    ] {
        let (_, v) = first(&mut e, sql);
        assert_eq!(spg_engine::eval::value_to_text(&v), want, "{sql}");
    }
    let (ty, _) = first(&mut e, "select proargtypes[0:1] from pg_proc limit 1");
    assert_eq!(ty, DataType::OidArray);
    e.execute("create table iv (k int2vector, o oidvector)")
        .unwrap();
    e.execute("insert into iv values ('1 2', '3 4')").unwrap();
    let (ty, v) = first(&mut e, "select k[0:1] from iv");
    assert_eq!(
        (ty, spg_engine::eval::value_to_text(&v)),
        (DataType::SmallIntArray, "{1,2}".into())
    );
    let (ty, v) = first(&mut e, "select o[0:1] from iv");
    assert_eq!(
        (ty, spg_engine::eval::value_to_text(&v)),
        (DataType::OidArray, "{3,4}".into())
    );
}
