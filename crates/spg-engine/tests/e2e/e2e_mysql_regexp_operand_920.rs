//! 9.2.0 — MySQL's `REGEXP` lowers onto the same call as PostgreSQL's `~`,
//! but MySQL matches any operand as a string, so the refusal PostgreSQL makes
//! for a non-text operand stays out of the MySQL dialect.

use spg_engine::{Engine, QueryResult};

#[test]
fn mysql_regexp_takes_an_integer_operand() {
    let mut e = Engine::new();
    e.set_mysql_dialect(true);
    e.execute("CREATE TABLE t (a INT)").unwrap();
    let QueryResult::Rows { rows, .. } = e.execute("SELECT a REGEXP '1' FROM t").unwrap() else {
        panic!("expected rows");
    };
    let [] = rows.as_slice() else {
        panic!("no row was inserted: {rows:?}")
    };
}
