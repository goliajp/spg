//! 9.2.0 — a MySQL session's CREATE TABLE … SELECT of a bare
//! `CAST(… AS DATETIME)` makes a column of whole seconds; the same
//! statement in a log a release before 9.2.0 wrote replays to the column
//! that release made, which keeps a later fraction of a second.

use spg_engine::{Engine, QueryResult};

fn microseconds(older: bool) -> String {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    e.replay_as_older_release(older);
    e.execute("CREATE TABLE c AS SELECT CAST('2026-01-01 00:00:00' AS DATETIME) AS a")
        .unwrap();
    e.replay_as_older_release(false);
    e.execute("INSERT INTO c VALUES ('2026-01-02 00:00:00.4')")
        .unwrap();
    let sql = "SELECT MICROSECOND(a) FROM c WHERE a > '2026-01-01 12:00:00'";
    match e.execute(sql).unwrap() {
        QueryResult::Rows { rows, .. } => spg_engine::eval::value_to_text(&rows[0].values[0]),
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_older_release_ctas_replays_to_the_column_it_made() {
    assert_eq!(microseconds(false), "0");
    assert_eq!(microseconds(true), "400000");
}
