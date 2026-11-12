//! MySQL computes `+ - *` over integers in BIGINT: `2147483647 + 1` is
//! 2147483648 and an INT column at its maximum doubles without error, in
//! the select list and in WHERE alike. SPG followed PostgreSQL's int4 and
//! answered "integer out of range". Expected values are MySQL 9's.

use spg_engine::{Engine, QueryResult};

fn one(e: &mut Engine, sql: &str) -> String {
    let QueryResult::Rows { rows, .. } = e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x}"))
    else {
        panic!("{sql}: no rows");
    };
    rows.iter()
        .map(|r| format!("{:?}", r.values))
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn mysql_integer_arithmetic_is_computed_in_bigint() {
    let mut e = Engine::new();
    e.set_mysql_dialect(true);
    e.execute("create table t (id int not null, s smallint)")
        .unwrap();
    e.execute("insert into t values (2147483647, 32767)")
        .unwrap();
    for (sql, want) in [
        ("select 2147483647 + 1", "[BigInt(2147483648)]"),
        ("select id + 1 from t", "[BigInt(2147483648)]"),
        ("select id * 2 from t", "[BigInt(4294967294)]"),
        ("select -2147483647 - 2", "[BigInt(-2147483649)]"),
        ("select s + s from t", "[BigInt(65534)]"),
        (
            "select count(*) from t where id + 1 > 2147483647",
            "[BigInt(1)]",
        ),
        (
            "select id from t where id * 2 = 4294967294",
            "[Int(2147483647)]",
        ),
    ] {
        assert_eq!(one(&mut e, sql), want, "{sql}");
    }
}
