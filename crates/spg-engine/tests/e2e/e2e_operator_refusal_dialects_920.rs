//! 9.2.0 — the comparisons refused before a row is read are only those a
//! row would be refused for: not in MySQL, which compares a date with a
//! number, and not over a column of a type made here.

use spg_engine::Engine;

#[test]
fn mysql_compares_a_date_with_a_number() {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    e.execute("CREATE TABLE t (i INT, d DATE)").unwrap();
    e.execute("SELECT * FROM t WHERE d = i").unwrap();
}

#[test]
fn a_column_of_a_user_type_is_not_refused_from_its_storage() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TYPE pair AS (x int, y text)",
        "CREATE TABLE w (c pair, n int)",
        "SELECT * FROM w WHERE c = ROW(1, 'x')",
        "SELECT * FROM w WHERE c = ROW(n, 'x')",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
}
