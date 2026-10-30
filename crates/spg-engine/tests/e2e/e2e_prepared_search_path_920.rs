//! 9.2.0 — a prepared statement resolves a name on its own session's
//! search path. SPG folded its constants before setting that path up for
//! the thread, so `'5'::pos` read the path of whatever statement the
//! thread had last run: a pooled client's domain check passed or failed
//! by the thread it landed on.

use spg_engine::Engine;

#[test]
fn a_prepared_statement_folds_on_its_own_path() {
    let mut other = Engine::new();
    other.execute("CREATE SCHEMA sa").unwrap();
    other.execute("SET search_path = sa, public").unwrap();
    let mut e = Engine::new();
    for sql in [
        "CREATE SCHEMA sa",
        "CREATE DOMAIN sa.pos AS int CHECK (value > 0)",
        "CREATE DOMAIN public.pos AS int CHECK (value > 10)",
    ] {
        e.execute(sql).unwrap();
    }
    let stmt = e.prepare("SELECT '5'::pos").unwrap();
    // the thread last ran a statement on `sa, public`
    other.execute("SELECT 1").unwrap();
    let err = e
        .execute_prepared(stmt, &[])
        .expect_err("public.pos refuses 5");
    assert_eq!(spg_engine::sqlstate::error_to_wire(&err).0, "23514");
}
