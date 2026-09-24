//! 9.2.0 — a transaction's settings changes end with it the way
//! PostgreSQL's do.
//!
//! PostgreSQL: "If SET (or equivalently SET SESSION) is issued within a
//! transaction that is later aborted, the effects of the SET command
//! disappear when the transaction is rolled back. Once the surrounding
//! transaction is committed, the effects will persist until the end of
//! the session." A `SET LOCAL` lasts until the transaction ends, and a
//! later plain `SET` of the same name in the same transaction is what
//! COMMIT keeps; `ROLLBACK TO SAVEPOINT` undoes both kinds made after the
//! savepoint. SPG undid `SET LOCAL` only: after `SET search_path = s1;
//! BEGIN; SET search_path = s2; ROLLBACK` it answered `s2`.

use spg_engine::{Engine, QueryResult};

fn show(e: &mut Engine, name: &str) -> String {
    match e
        .execute(&format!("SHOW {name}"))
        .unwrap_or_else(|err| panic!("SHOW {name}: {err:?}"))
    {
        QueryResult::Rows { rows, .. } => match &rows[0].values[0] {
            spg_storage::Value::Text(s) => s.to_string(),
            v => panic!("unexpected {v:?}"),
        },
        o => panic!("expected rows, got {o:?}"),
    }
}

fn run(e: &mut Engine, script: &str) {
    for sql in script.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        e.execute(sql)
            .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
    }
}

/// `(script, expected work_mem afterwards)`.
const CASES: &[(&str, &str)] = &[
    (
        "SET work_mem = '1MB'; BEGIN; SET work_mem = '2MB'; ROLLBACK",
        "1MB",
    ),
    (
        "SET work_mem = '1MB'; BEGIN; SET work_mem = '2MB'; COMMIT",
        "2MB",
    ),
    (
        "SET work_mem = '1MB'; BEGIN; SET LOCAL work_mem = '2MB'; COMMIT",
        "1MB",
    ),
    // A plain SET after a SET LOCAL of the same name is what COMMIT keeps,
    // and so is one before it.
    (
        "SET work_mem = '1MB'; BEGIN; SET LOCAL work_mem = '2MB'; SET work_mem = '3MB'; COMMIT",
        "3MB",
    ),
    (
        "SET work_mem = '1MB'; BEGIN; SET work_mem = '3MB'; SET LOCAL work_mem = '2MB'; COMMIT",
        "3MB",
    ),
    (
        "SET work_mem = '1MB'; BEGIN; SET work_mem = '3MB'; SET LOCAL work_mem = '2MB'; ROLLBACK",
        "1MB",
    ),
    // ROLLBACK TO undoes both kinds made after the savepoint.
    (
        "SET work_mem = '1MB'; BEGIN; SET work_mem = '2MB'; SAVEPOINT sp; SET work_mem = '3MB'; ROLLBACK TO sp; COMMIT",
        "2MB",
    ),
    (
        "SET work_mem = '1MB'; BEGIN; SAVEPOINT sp; SET LOCAL work_mem = '3MB'; ROLLBACK TO sp; COMMIT",
        "1MB",
    ),
    (
        "SET work_mem = '1MB'; BEGIN; SAVEPOINT sp; SET work_mem = '3MB'; RELEASE sp; COMMIT",
        "3MB",
    ),
    (
        "SET work_mem = '1MB'; BEGIN; SAVEPOINT sp; SET work_mem = '3MB'; RELEASE sp; ROLLBACK",
        "1MB",
    ),
    // set_config and RESET are SET in other spellings.
    (
        "SET work_mem = '1MB'; BEGIN; SELECT set_config('work_mem', '2MB', false); ROLLBACK",
        "1MB",
    ),
    (
        "SET work_mem = '1MB'; BEGIN; SELECT set_config('work_mem', '2MB', false); COMMIT",
        "2MB",
    ),
    (
        "SET work_mem = '1MB'; BEGIN; RESET work_mem; ROLLBACK",
        "1MB",
    ),
    ("SET work_mem = '1MB'; BEGIN; RESET ALL; ROLLBACK", "1MB"),
];

#[test]
fn settings_changed_in_a_transaction_end_with_it() {
    for (script, want) in CASES {
        let mut e = Engine::new();
        run(&mut e, script);
        assert_eq!(&show(&mut e, "work_mem"), want, "{script}");
    }
}

/// The search path is a setting like any other, and the one whose
/// leftover sends writes to the wrong schema.
#[test]
fn a_rolled_back_search_path_does_not_decide_where_writes_go() {
    let mut e = Engine::new();
    run(
        &mut e,
        "CREATE SCHEMA s1; CREATE SCHEMA s2; CREATE TABLE s1.t (id INT); \
         CREATE TABLE s2.t (id INT); SET search_path = s1; BEGIN; \
         SET search_path = s2; ROLLBACK; INSERT INTO t VALUES (1)",
    );
    match e.execute("SELECT count(*) FROM s1.t").unwrap() {
        QueryResult::Rows { rows, .. } => {
            assert_eq!(rows[0].values[0], spg_storage::Value::BigInt(1));
        }
        o => panic!("{o:?}"),
    }
}
