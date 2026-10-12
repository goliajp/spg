//! DECLARE with %TYPE / %ROWTYPE.

use spg_engine::Engine;

fn ddl(e: &mut Engine, sql: &str) {
    e.execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
}

#[test]
fn declare_percent_type_with_default_parses() {
    let mut e = Engine::new();
    ddl(&mut e, "CREATE TABLE t (id INT, name TEXT)");
    ddl(
        &mut e,
        "DO $$ DECLARE x t.id%TYPE := 42; \
         BEGIN ASSERT x = 42; END $$;",
    );
}

#[test]
fn declare_percent_type_text_column_with_default() {
    let mut e = Engine::new();
    ddl(&mut e, "CREATE TABLE u (label TEXT)");
    ddl(
        &mut e,
        "DO $$ DECLARE msg u.label%TYPE := 'hello'; \
         BEGIN ASSERT msg = 'hello'; END $$;",
    );
}

#[test]
fn declare_percent_rowtype_with_default() {
    // a row variable starts as a row, never a scalar
    let mut e = Engine::new();
    ddl(&mut e, "CREATE TABLE r (id INT)");
    ddl(
        &mut e,
        "DO $$ DECLARE row r%ROWTYPE := ROW(1); \
         BEGIN ASSERT row.id = 1; END $$;",
    );
    let err = e
        .execute("DO $$ DECLARE row r%ROWTYPE := 1; BEGIN NULL; END $$;")
        .unwrap_err();
    let msg = format!("{err}");
    assert!(
        msg.contains("cannot assign non-composite value to a record variable"),
        "{msg}"
    );
}
