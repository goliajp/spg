//! 9.2.0 — `Engine::copy_from_buffer` binds its relation once, not for
//! each record: a BEFORE row trigger that calls
//! `set_config('search_path', 'nowhere', true)` leaves the later records
//! and the statement triggers at the end on the relation the COPY named.
//! PostgreSQL 18.6 answers `COPY 3` and `3` for the same steps.

use spg_engine::{Engine, QueryResult};
use spg_sql::ast::CopyOptions;

fn one(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x:?}")) {
        QueryResult::Rows { rows, .. } => spg_engine::eval::value_to_text(&rows[0].values[0]),
        other => panic!("{sql}: {other:?}"),
    }
}

#[test]
fn a_trigger_that_moves_the_path_moves_no_record() {
    let mut e = Engine::new();
    for sql in [
        "CREATE SCHEMA s2",
        "CREATE TABLE s2.u (id int)",
        "CREATE FUNCTION trg() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN \
         PERFORM set_config('search_path', 'nowhere', true); RETURN NEW; END$$",
        "CREATE TRIGGER tg BEFORE INSERT ON s2.u FOR EACH ROW EXECUTE FUNCTION trg()",
        "SET search_path = s2, public",
    ] {
        e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x:?}"));
    }
    let r = e.copy_from_buffer("u", None, &CopyOptions::default(), "1\n2\n3\n");
    assert!(
        matches!(r, Ok(QueryResult::CommandOk { affected: 3, .. })),
        "{r:?}"
    );
    assert_eq!(one(&mut e, "SELECT count(*) FROM s2.u"), "3");
}
