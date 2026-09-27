//! 9.2.0 — DDL refuses an expression naming a column or a function that
//! does not exist, as PostgreSQL 18.6 does when the DDL runs.
//!
//! SPG stored CHECK, DEFAULT, generated, index, policy and domain
//! expressions unread: `CHECK (nosuchcol > 0)` was accepted, and the table
//! could then take no row. Sentences and codes measured against PG 18.6.

use spg_engine::Engine;

fn err(e: &mut Engine, sql: &str) -> String {
    let err = e.execute(sql).expect_err(sql);
    let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
    let msg = msg
        .strip_prefix("eval: type mismatch: ")
        .or_else(|| msg.strip_prefix("unsupported: "))
        .unwrap_or(&msg);
    format!("{code} {msg}")
}

fn ok(e: &mut Engine, sql: &str) {
    e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x:?}"));
}

#[test]
fn stored_expressions_must_name_what_exists() {
    let mut e = Engine::new();
    ok(&mut e, "CREATE TABLE t (a int, v text)");
    let col = "42703 column \"nosuchcol\" does not exist";
    let func0 = "42883 function nosuchfn() does not exist";
    let func1 = "42883 function nosuchfn(integer) does not exist";
    for (sql, want) in [
        ("CREATE TABLE x (a int CHECK (nosuchcol > 0))", col),
        ("CREATE TABLE x (a int DEFAULT nosuchfn())", func0),
        (
            "CREATE TABLE x (a int, b int GENERATED ALWAYS AS (nosuchcol + 1) STORED)",
            col,
        ),
        (
            "CREATE TABLE x (a int, CONSTRAINT c CHECK (a > nosuchfn()))",
            func0,
        ),
        ("ALTER TABLE t ADD CHECK (nosuchcol > 0)", col),
        ("ALTER TABLE t ALTER COLUMN a SET DEFAULT nosuchfn()", func0),
        (
            "ALTER TABLE t ALTER COLUMN a SET DEFAULT a",
            "0A000 cannot use column reference in DEFAULT expression",
        ),
        (
            "ALTER TABLE t ADD COLUMN c int GENERATED ALWAYS AS (nosuchcol + 1) STORED",
            col,
        ),
        ("ALTER TABLE t ADD COLUMN d int DEFAULT nosuchfn()", func0),
        ("CREATE INDEX ON t (a) WHERE nosuchcol > 0", col),
        ("CREATE INDEX ON t (nosuchfn(a))", func1),
        ("CREATE POLICY p ON t USING (nosuchcol > 0)", col),
        ("CREATE POLICY p ON t WITH CHECK (nosuchfn(a))", func1),
        ("CREATE DOMAIN d AS int CHECK (nosuchfn(VALUE))", func1),
    ] {
        assert_eq!(err(&mut e, sql), want, "{sql}");
    }
    // What does exist is taken.
    for sql in [
        "CREATE SEQUENCE s",
        "CREATE TABLE y (a int CHECK (a > 0) DEFAULT nextval('s'), b int GENERATED ALWAYS AS (a + 1) STORED, \
         c timestamptz DEFAULT now(), d text DEFAULT current_user, CHECK (a < 1000))",
        "ALTER TABLE t ADD CHECK (a > 0 AND length(v) < 100)",
        "ALTER TABLE t ALTER COLUMN v SET DEFAULT upper('x')",
        "CREATE INDEX ON t (lower(v)) WHERE a > 0",
        "CREATE POLICY p ON t USING (v = current_user)",
        "CREATE DOMAIN d AS int CHECK (VALUE > 0)",
        "INSERT INTO y (a) VALUES (5)",
    ] {
        ok(&mut e, sql);
    }
}
