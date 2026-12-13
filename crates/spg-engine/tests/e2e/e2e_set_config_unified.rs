//! v7.38 (read01 P3.20) — set_config writes to the same session store as
//! SET, so set_config / SHOW / current_setting / pg_settings all agree,
//! and SHOW resolves dotted custom GUC names. Verified vs live PG 18.4.

use spg_engine::{Engine, QueryResult};

fn scalar(e: &mut Engine, sql: &str) -> Option<String> {
    match e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"))
    {
        QueryResult::Rows { rows, .. } => match &rows[0].values[0] {
            spg_storage::Value::Text(s) => Some(s.to_string()),
            spg_storage::Value::Null => None,
            v => panic!("unexpected {v:?}"),
        },
        o => panic!("expected rows, got {o:?}"),
    }
}

#[test]
fn set_config_writes_and_unifies_all_read_paths() {
    let mut e = Engine::new();
    assert_eq!(
        scalar(&mut e, "SELECT set_config('work_mem', '128MB', false)").as_deref(),
        Some("128MB")
    );
    // All three read surfaces now agree with the write.
    assert_eq!(scalar(&mut e, "SHOW work_mem").as_deref(), Some("128MB"));
    assert_eq!(
        scalar(&mut e, "SELECT current_setting('work_mem')").as_deref(),
        Some("128MB")
    );
    // v7.39 (round 522) — the read paths agree, and PG spells the answer
    // two ways: SHOW and current_setting give the human form while
    // `pg_settings.setting` gives the bare count of the row's unit.
    // Measured: `set_config('work_mem','128MB')` → setting `131072`, kB.
    // This asserted `128MB` here, which was SPG's own spelling.
    assert_eq!(
        scalar(
            &mut e,
            "SELECT setting FROM pg_settings WHERE name = 'work_mem'"
        )
        .as_deref(),
        Some("131072")
    );
    // A custom namespaced GUC set via set_config is visible via SHOW's
    // dotted-name form and current_setting.
    e.execute("SELECT set_config('myapp.tenant', 'acme', false)")
        .unwrap();
    assert_eq!(scalar(&mut e, "SHOW myapp.tenant").as_deref(), Some("acme"));
    assert_eq!(
        scalar(&mut e, "SELECT current_setting('myapp.tenant')").as_deref(),
        Some("acme")
    );
}

#[test]
fn set_config_local_reverts_and_validates() {
    let mut e = Engine::new();
    e.execute("SELECT set_config('work_mem', '64MB', false)")
        .unwrap();
    // is_local = true is transaction-scoped like SET LOCAL.
    e.execute("BEGIN").unwrap();
    e.execute("SELECT set_config('work_mem', '256MB', true)")
        .unwrap();
    assert_eq!(scalar(&mut e, "SHOW work_mem").as_deref(), Some("256MB"));
    e.execute("COMMIT").unwrap();
    assert_eq!(scalar(&mut e, "SHOW work_mem").as_deref(), Some("64MB"));
    // An invalid value is rejected the same way SET rejects it.
    assert!(
        e.execute("SELECT set_config('work_mem', 'bogus', false)")
            .is_err()
    );
}

/// A NULL value is `SET LOCAL name TO DEFAULT` when `is_local`: the old
/// value comes back when the statement (outside a block) or the transaction
/// ends, and the call answers the default. PostgreSQL 18.6 answers each
/// value asserted here.
#[test]
fn set_config_null_local_resets_only_until_the_end() {
    let mut e = Engine::new();
    for sql in [
        "SET my.x = '0'",
        "DO $$BEGIN PERFORM set_config('my.x', NULL, true); END$$",
    ] {
        e.execute(sql).unwrap();
    }
    let x = "SELECT current_setting('my.x', true)";
    assert_eq!(scalar(&mut e, x).as_deref(), Some("0"), "after DO");
    for sql in [
        "CREATE TABLE tq (a int)",
        "CREATE FUNCTION trg_q() RETURNS trigger LANGUAGE plpgsql AS \
         $$BEGIN PERFORM set_config('my.x', NULL, true); RETURN NULL; END$$",
        "CREATE TRIGGER q AFTER INSERT ON tq FOR EACH STATEMENT EXECUTE FUNCTION trg_q()",
        "INSERT INTO tq VALUES (1)",
    ] {
        e.execute(sql).unwrap();
    }
    assert_eq!(scalar(&mut e, x).as_deref(), Some("0"), "after trigger");
    let null_local = "SELECT set_config('my.x', NULL, true)";
    assert_eq!(scalar(&mut e, null_local).as_deref(), Some(""));
    assert_eq!(scalar(&mut e, x).as_deref(), Some("0"), "after the call");
    e.execute("SET work_mem = '2MB'").unwrap();
    e.execute("BEGIN").unwrap();
    let wm = "SELECT set_config('work_mem', NULL, true)";
    assert_eq!(scalar(&mut e, wm).as_deref(), Some("4MB"));
    let show = "SELECT current_setting('work_mem')";
    assert_eq!(scalar(&mut e, show).as_deref(), Some("4MB"), "in block");
    e.execute("COMMIT").unwrap();
    assert_eq!(scalar(&mut e, show).as_deref(), Some("2MB"), "after COMMIT");
}

#[test]
fn set_config_null_local_restores_the_savepoint_and_rollback() {
    let mut e = Engine::new();
    for sql in ["SET work_mem = '2MB'", "BEGIN", "SAVEPOINT before_reset"] {
        e.execute(sql).unwrap();
    }
    let reset = "SELECT set_config('WORK_MEM', NULL, true)";
    let show = "SELECT current_setting('work_mem')";
    assert_eq!(scalar(&mut e, reset).as_deref(), Some("4MB"));
    assert_eq!(scalar(&mut e, show).as_deref(), Some("4MB"));
    e.execute("ROLLBACK TO before_reset").unwrap();
    assert_eq!(scalar(&mut e, show).as_deref(), Some("2MB"));
    assert_eq!(scalar(&mut e, reset).as_deref(), Some("4MB"));
    e.execute("ROLLBACK").unwrap();
    assert_eq!(scalar(&mut e, show).as_deref(), Some("2MB"));
}

#[test]
fn set_config_null_local_preserves_extension_dialect_and_foreign_keys() {
    let mut e = Engine::new();
    assert_eq!(
        scalar(&mut e, "SELECT set_config('sql_mode', NULL, true)"),
        None
    );
    assert_eq!(
        scalar(
            &mut e,
            "SELECT set_config('foreign_key_checks', NULL, true)"
        ),
        None
    );
    let orphan = "CREATE TABLE orphan (a int REFERENCES nosuch (a))";
    let refused = format!("{:?}", e.execute(orphan).unwrap_err());
    assert!(refused.contains("nosuch"), "{refused}");
    assert_eq!(scalar(&mut e, "SELECT 'a' || 'b'").as_deref(), Some("ab"));
}
