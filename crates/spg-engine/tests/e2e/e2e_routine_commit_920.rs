//! 9.2.0 — what the engine tells a host about a DO block or CALL that
//! ended its transactions: how many COMMITs a failed one kept, so the
//! host logs it that far, and the COMMIT a recovery stops it at, so it
//! keeps what it kept whatever made it fail the first time.

use spg_engine::{Engine, QueryResult};

fn rows(e: &mut Engine) -> String {
    match e
        .execute("SELECT string_agg(a::text, ',' ORDER BY a) FROM t")
        .unwrap()
    {
        QueryResult::Rows { rows, .. } => spg_engine::eval::value_to_text(&rows[0].values[0]),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_failed_body_reports_the_commits_it_kept() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE t (a int)").unwrap();
    let failed = e.execute(
        "DO $$ BEGIN INSERT INTO t VALUES (1); COMMIT; INSERT INTO t VALUES (2); COMMIT; \
         INSERT INTO t VALUES (3); RAISE EXCEPTION 'late'; END $$",
    );
    assert!(failed.is_err());
    assert_eq!(e.routine_commits_kept(), Some(2));
    assert_eq!(rows(&mut e), "1,2");
    // a body that succeeds, or fails before any COMMIT, keeps nothing apart
    e.execute("DO $$ BEGIN INSERT INTO t VALUES (4); COMMIT; END $$")
        .unwrap();
    assert_eq!(e.routine_commits_kept(), None);
    assert!(
        e.execute("DO $$ BEGIN INSERT INTO t VALUES (5); RAISE EXCEPTION 'x'; END $$")
            .is_err()
    );
    assert_eq!(e.routine_commits_kept(), None);
    assert_eq!(rows(&mut e), "1,2,4");
}

#[test]
fn a_replayed_body_stops_at_the_commit_it_was_logged_with() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE t (a int)").unwrap();
    e.set_replay_commit_limit(Some(1));
    // the failure that cut it short the first time need not recur
    e.execute(
        "DO $$ BEGIN INSERT INTO t VALUES (1); COMMIT; INSERT INTO t VALUES (2); COMMIT; END $$",
    )
    .unwrap();
    assert_eq!(rows(&mut e), "1");
    // the limit is the next statement's alone
    e.execute(
        "DO $$ BEGIN INSERT INTO t VALUES (3); COMMIT; INSERT INTO t VALUES (4); COMMIT; END $$",
    )
    .unwrap();
    assert_eq!(rows(&mut e), "1,3,4");
}
