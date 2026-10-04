//! 9.2.0 — an embedded engine's search path leaves out a schema the role
//! cannot use, from the first statement after the role changes, as on
//! PostgreSQL 18.6 (`function f(integer) does not exist`).

use spg_engine::Engine;

#[test]
fn an_embedded_path_skips_a_schema_the_role_cannot_use() {
    let mut e = Engine::new();
    for sql in [
        "CREATE ROLE ck",
        "CREATE SCHEMA s8",
        "CREATE FUNCTION s8.f(int) RETURNS int LANGUAGE sql AS 'SELECT $1'",
        "SET search_path = s8, public",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    e.execute("SELECT f(1)").unwrap();
    e.execute("SET ROLE ck").unwrap();
    let refused = format!("{}", e.execute("SELECT f(1)").unwrap_err());
    assert!(
        refused.contains("function f(integer) does not exist"),
        "{refused}"
    );
    e.execute("RESET ROLE").unwrap();
    e.execute("SELECT f(1)").unwrap();
}
