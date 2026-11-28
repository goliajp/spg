//! 9.2.0 — a SQL/JSON DEFAULT behavior PostgreSQL 18.6 refuses for the
//! call it holds is refused under that call: an aggregate or a
//! set-returning call at the top of a JSON_VALUE / JSON_QUERY DEFAULT, and
//! an aggregate anywhere in, or a set-returning call at the top of, a
//! JSON_TABLE column's. SPG carried no position for the first two, and
//! answered the JSON_TABLE ones as functions that do not exist.

use crate::common;
use crate::e2e_error_position_900::{at, open, refused};

const ONLY: &str =
    "can only specify a constant, non-aggregate function, or operator expression for DEFAULT";
const SET: &str = "DEFAULT expression must not return a set";
const FROM: &str = "aggregate functions are not allowed in functions in FROM";

#[test]
fn a_refused_default_behavior_points_at_its_call() {
    let dir = common::tmp_base().join(format!("spg-e2e-sqljson-dflt-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for (sql, needle, code, want) in [
        (
            "SELECT JSON_VALUE('1', '$' DEFAULT sum(2) ON EMPTY)",
            "sum(2)",
            "42804",
            ONLY,
        ),
        (
            "SELECT JSON_QUERY('{\"a\":1}', '$.b' DEFAULT count(*) ON ERROR)",
            "count(*)",
            "42804",
            ONLY,
        ),
        (
            "SELECT sum(1), JSON_VALUE('1', '$.b' DEFAULT sum(2) ON EMPTY)",
            "sum(2)",
            "42804",
            ONLY,
        ),
        (
            "SELECT JSON_VALUE('1', '$' DEFAULT unnest('{1}'::int[]) ON EMPTY)",
            "unnest",
            "42804",
            SET,
        ),
        (
            "SELECT * FROM JSON_TABLE('1', '$' COLUMNS (x int PATH '$' DEFAULT 1 + max(1) ON EMPTY))",
            "max(1)",
            "42803",
            FROM,
        ),
        (
            "SELECT * FROM JSON_TABLE('1', '$' COLUMNS (x int PATH '$' DEFAULT 1 ON EMPTY, \
             y int PATH '$.c' DEFAULT count(*) ON ERROR))",
            "count(*)",
            "42803",
            FROM,
        ),
        (
            "SELECT * FROM JSON_TABLE('1', '$' COLUMNS (x int PATH '$' DEFAULT generate_series(1, 2) ON EMPTY))",
            "generate_series",
            "42804",
            SET,
        ),
    ] {
        let (got_code, msg, pos) = refused(&mut s, sql);
        assert_eq!((got_code.as_str(), msg.as_str()), (code, want), "{sql}");
        assert_eq!(pos.as_deref(), Some(at(sql, needle).as_str()), "{sql}");
    }
    // `1 + sum(1)` is an operator expression: PostgreSQL computes it
    let sql = "SELECT JSON_VALUE('1', '$.b' DEFAULT 1 + sum(1) ON EMPTY)";
    let msgs = crate::e2e_error_position_900::query(&mut s, sql);
    assert!(msgs.iter().all(|m| m.ty != b'E'), "{sql}");
}
