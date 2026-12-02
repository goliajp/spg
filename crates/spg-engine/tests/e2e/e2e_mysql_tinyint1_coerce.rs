//! A MySQL BOOLEAN or TINYINT(1) column is a TINYINT: mysqldump writes its
//! values as integers, and it holds any number a TINYINT does.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

// MySQL semantics, so a MySQL session: PostgreSQL has no int-to-boolean
// assignment and refuses the same INSERT
fn mysql() -> Engine {
    let mut e = Engine::new();
    e.set_mysql_dialect(true);
    e
}

fn rows(r: QueryResult) -> Vec<Vec<Value<'static>>> {
    match r {
        QueryResult::Rows { rows, .. } => rows.into_iter().map(|r| r.values).collect(),
        _ => panic!("expected rows"),
    }
}

#[test]
fn an_inserted_one_is_one() {
    let mut e = mysql();
    e.execute("CREATE TABLE t (id INT NOT NULL, flag TINYINT(1) NOT NULL)")
        .unwrap();
    e.execute("INSERT INTO t VALUES (1, 1)").unwrap();
    let r = rows(e.execute("SELECT flag FROM t").unwrap());
    assert_eq!(r[0][0], Value::SmallInt(1));
}

#[test]
fn an_inserted_zero_is_zero() {
    let mut e = mysql();
    e.execute("CREATE TABLE t (id INT NOT NULL, flag TINYINT(1) NOT NULL)")
        .unwrap();
    e.execute("INSERT INTO t VALUES (1, 0)").unwrap();
    let r = rows(e.execute("SELECT flag FROM t").unwrap());
    assert_eq!(r[0][0], Value::SmallInt(0));
}

#[test]
fn insert_mixed_int_literals_round_trip() {
    let mut e = mysql();
    e.execute("CREATE TABLE t (id INT NOT NULL, flag TINYINT(1) NOT NULL)")
        .unwrap();
    e.execute("INSERT INTO t VALUES (1, 0), (2, 1), (3, 1)")
        .unwrap();
    let r = rows(e.execute("SELECT flag FROM t ORDER BY id").unwrap());
    assert_eq!(r[0][0], Value::SmallInt(0));
    assert_eq!(r[1][0], Value::SmallInt(1));
    assert_eq!(r[2][0], Value::SmallInt(1));
}

#[test]
fn any_tinyint_is_held() {
    let mut e = mysql();
    e.execute("CREATE TABLE t (id INT NOT NULL, flag TINYINT(1) NOT NULL)")
        .unwrap();
    e.execute("INSERT INTO t VALUES (1, 2), (2, 99), (3, -1)")
        .unwrap();
    let r = rows(e.execute("SELECT flag FROM t ORDER BY id").unwrap());
    assert_eq!(r[0][0], Value::SmallInt(2));
    assert_eq!(r[1][0], Value::SmallInt(99));
    assert_eq!(r[2][0], Value::SmallInt(-1));
}

#[test]
fn null_remains_null_for_nullable_column() {
    let mut e = mysql();
    e.execute("CREATE TABLE t (id INT NOT NULL, flag TINYINT(1) NULL)")
        .unwrap();
    e.execute("INSERT INTO t VALUES (1, NULL)").unwrap();
    let r = rows(e.execute("SELECT flag FROM t").unwrap());
    assert_eq!(r[0][0], Value::Null);
}

#[test]
fn update_int_to_tinyint1_coerces() {
    let mut e = mysql();
    e.execute("CREATE TABLE t (id INT NOT NULL, flag TINYINT(1) NOT NULL)")
        .unwrap();
    e.execute("INSERT INTO t VALUES (1, 0)").unwrap();
    e.execute("UPDATE t SET flag = 1 WHERE id = 1").unwrap();
    let r = rows(e.execute("SELECT flag FROM t").unwrap());
    assert_eq!(r[0][0], Value::SmallInt(1));
}

#[test]
fn a_number_past_tinyint_is_refused() {
    let mut e = mysql();
    e.execute("CREATE TABLE t (id INT NOT NULL, flag TINYINT(1) NOT NULL)")
        .unwrap();
    let err = e.execute("INSERT INTO t VALUES (1, 1000000)").unwrap_err();
    assert!(
        err.to_string()
            .contains("Out of range value for column 'flag' at row 1")
    );
}

#[test]
fn true_and_false_are_one_and_zero() {
    let mut e = mysql();
    e.execute("CREATE TABLE t (id INT NOT NULL, flag TINYINT(1) NOT NULL)")
        .unwrap();
    e.execute("INSERT INTO t VALUES (1, TRUE), (2, FALSE)")
        .unwrap();
    let r = rows(e.execute("SELECT flag FROM t ORDER BY id").unwrap());
    assert_eq!(r[0][0], Value::SmallInt(1));
    assert_eq!(r[1][0], Value::SmallInt(0));
}

#[test]
fn boolean_is_the_same_type() {
    let mut e = mysql();
    e.execute("CREATE TABLE t (id INT NOT NULL, flag BOOLEAN NOT NULL)")
        .unwrap();
    e.execute("INSERT INTO t VALUES (1, 0), (2, 1)").unwrap();
    let r = rows(e.execute("SELECT flag FROM t ORDER BY id").unwrap());
    assert_eq!(r[0][0], Value::SmallInt(0));
    assert_eq!(r[1][0], Value::SmallInt(1));
}
