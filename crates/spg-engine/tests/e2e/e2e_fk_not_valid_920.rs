//! 9.2.0 — a foreign key added `NOT VALID`, and the catalog's account of
//! every foreign key. Each answer here is PostgreSQL 18's, measured.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn cells(e: &mut Engine, sql: &str) -> Vec<Vec<Value<'static>>> {
    match e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"))
    {
        QueryResult::Rows { rows, .. } => rows.into_iter().map(|r| r.values).collect(),
        other => panic!("{sql}: {other:?}"),
    }
}

fn validated(e: &mut Engine) -> Value<'static> {
    cells(
        e,
        "SELECT convalidated FROM pg_constraint WHERE conname = 'nfk'",
    )
    .remove(0)
    .remove(0)
}

fn fresh() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE nvp (id int PRIMARY KEY)",
        "CREATE TABLE nvc (id int, pid int)",
        "INSERT INTO nvp VALUES (1)",
        "INSERT INTO nvc VALUES (1, 1), (2, 99)",
    ] {
        e.execute(sql).unwrap();
    }
    e
}

/// Added over a row that breaks it, the key stands unvalidated, checks
/// every new row and every parent change, lets the old row's other
/// columns change, and validates once that row is gone.
#[test]
fn a_foreign_key_added_not_valid_checks_new_rows_only_until_validated() {
    let mut e = fresh();
    e.execute("ALTER TABLE nvc ADD CONSTRAINT nfk FOREIGN KEY (pid) REFERENCES nvp (id) NOT VALID")
        .unwrap();
    assert_eq!(validated(&mut e), Value::Bool(false));
    assert!(e.execute("INSERT INTO nvc VALUES (3, 77)").is_err());
    e.execute("UPDATE nvc SET id = 20 WHERE id = 2").unwrap();
    assert!(e.execute("DELETE FROM nvp WHERE id = 1").is_err());
    let refused = e
        .execute("ALTER TABLE nvc VALIDATE CONSTRAINT nfk")
        .unwrap_err();
    assert!(
        format!("{refused}").contains("violates foreign key constraint \"nfk\""),
        "{refused}"
    );
    assert_eq!(validated(&mut e), Value::Bool(false));
    e.execute("DELETE FROM nvc WHERE pid = 99").unwrap();
    e.execute("ALTER TABLE nvc VALIDATE CONSTRAINT nfk")
        .unwrap();
    assert_eq!(validated(&mut e), Value::Bool(true));
}

/// Without NOT VALID the same ADD is refused, as before.
#[test]
fn a_foreign_key_added_valid_still_checks_the_rows_there() {
    let mut e = fresh();
    assert!(
        e.execute("ALTER TABLE nvc ADD CONSTRAINT nfk FOREIGN KEY (pid) REFERENCES nvp (id)")
            .is_err()
    );
}

/// An unvalidated key is still unvalidated after a restart.
#[test]
fn not_valid_survives_a_snapshot() {
    let mut e = fresh();
    e.execute("ALTER TABLE nvc ADD CONSTRAINT nfk FOREIGN KEY (pid) REFERENCES nvp (id) NOT VALID")
        .unwrap();
    let mut back = Engine::restore_envelope(&e.snapshot()).expect("reload");
    assert_eq!(validated(&mut back), Value::Bool(false));
}

/// `pg_constraint` and `pg_get_constraintdef` say what each key was
/// declared with. DEFERRABLE, INITIALLY DEFERRED and MATCH FULL read as
/// their defaults, and the definition pg_dump restores a key from left
/// them out, so a deferrable key came back immediate.
#[test]
fn the_catalog_says_what_a_foreign_key_was_declared_with() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE kp (id int PRIMARY KEY, b int, UNIQUE (id, b))",
        "CREATE TABLE kc (id int, pid int, pb int, \
         CONSTRAINT k_plain FOREIGN KEY (pid) REFERENCES kp (id), \
         CONSTRAINT k_full FOREIGN KEY (pid, pb) REFERENCES kp (id, b) MATCH FULL ON DELETE CASCADE, \
         CONSTRAINT k_def FOREIGN KEY (pid) REFERENCES kp (id) DEFERRABLE INITIALLY DEFERRED)",
        "ALTER TABLE kc ADD CONSTRAINT k_nv FOREIGN KEY (pid) REFERENCES kp (id) NOT VALID",
    ] {
        e.execute(sql).unwrap();
    }
    let got: Vec<String> = cells(
        &mut e,
        "SELECT conname || '|' || condeferrable || '|' || condeferred || '|' || convalidated \
         || '|' || confmatchtype::text || '|' || pg_get_constraintdef(oid) FROM pg_constraint \
         WHERE conrelid = 'kc'::regclass AND contype = 'f' ORDER BY conname",
    )
    .into_iter()
    .map(|r| match &r[0] {
        Value::Text(t) => t.to_string(),
        other => panic!("{other:?}"),
    })
    .collect();
    assert_eq!(
        got,
        [
            "k_def|true|true|true|s|FOREIGN KEY (pid) REFERENCES kp(id) DEFERRABLE INITIALLY DEFERRED",
            "k_full|false|false|true|f|FOREIGN KEY (pid, pb) REFERENCES kp(id, b) MATCH FULL ON DELETE CASCADE",
            "k_nv|false|false|false|s|FOREIGN KEY (pid) REFERENCES kp(id) NOT VALID",
            "k_plain|false|false|true|s|FOREIGN KEY (pid) REFERENCES kp(id)",
        ]
    );
}

/// The unnamed spelling takes NOT VALID too, and is named as PostgreSQL
/// names it.
#[test]
fn an_unnamed_foreign_key_can_be_added_not_valid() {
    let mut e = fresh();
    e.execute("ALTER TABLE nvc ADD FOREIGN KEY (pid) REFERENCES nvp (id) NOT VALID")
        .unwrap();
    assert_eq!(
        cells(
            &mut e,
            "SELECT conname || '|' || convalidated FROM pg_constraint \
             WHERE conrelid = 'nvc'::regclass AND contype = 'f'"
        ),
        [[Value::text("nvc_pid_fkey|false")]]
    );
}
