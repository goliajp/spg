//! 9.2.0 — an embedder's `COPY … FREEZE` through `Engine::copy_from_buffer`
//! is refused where PostgreSQL 18.6 refuses it, as on the wire: the table
//! must be new in the current subtransaction and no cursor may be open.

use spg_engine::{Engine, EngineError, QueryResult};
use spg_sql::ast::CopyOptions;

fn sqlstate(r: Result<QueryResult, EngineError>) -> String {
    match r {
        Err(EngineError::Raised { sqlstate, .. }) => sqlstate.into_owned(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_buffer_copy_with_freeze_needs_a_new_table() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE ct (id int)").unwrap();
    let freeze = CopyOptions {
        freeze: true,
        ..CopyOptions::default()
    };
    assert_eq!(
        sqlstate(e.copy_from_buffer("ct", None, &freeze, "1\n")),
        "55000"
    );
    e.execute("BEGIN").unwrap();
    e.execute("TRUNCATE ct").unwrap();
    e.copy_from_buffer("ct", None, &freeze, "2\n").unwrap();
    e.execute("COMMIT").unwrap();
    e.execute("BEGIN").unwrap();
    e.execute("DECLARE c CURSOR FOR SELECT 1").unwrap();
    e.execute("TRUNCATE ct").unwrap();
    assert_eq!(
        sqlstate(e.copy_from_buffer("ct", None, &freeze, "3\n")),
        "25000"
    );
    // the refusal aborts the block
    assert!(e.execute("SELECT 1").is_err());
    e.execute("ROLLBACK").unwrap();
    match e.execute("SELECT id FROM ct").unwrap() {
        QueryResult::Rows { rows, .. } => {
            let ids: Vec<String> = rows
                .iter()
                .map(|r| spg_engine::eval::value_to_text(&r.values[0]))
                .collect();
            assert_eq!(ids, ["2"]);
        }
        other => panic!("{other:?}"),
    }
}
