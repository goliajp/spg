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

/// MySQL reads a CHAR without its trailing spaces, so `REGEXP` matches the
/// stripped value on both the compiled path (a literal pattern) and the
/// interpreter's.
#[test]
fn mysql_regexp_matches_a_char_stripped() {
    let mut e = Engine::new();
    e.set_mysql_dialect(true);
    e.execute("CREATE TABLE c (v CHAR(4))").unwrap();
    e.execute("INSERT INTO c VALUES ('ab')").unwrap();
    for sql in [
        "SELECT count(*) FROM c WHERE v REGEXP 'ab$'",
        "SELECT count(*) FROM c WHERE v REGEXP CONCAT('ab', '$')",
    ] {
        let QueryResult::Rows { rows, .. } = e.execute(sql).unwrap() else {
            panic!("{sql}: expected rows");
        };
        assert_eq!(
            spg_engine::eval::value_to_text(&rows[0].values[0]),
            "1",
            "{sql}"
        );
    }
}
