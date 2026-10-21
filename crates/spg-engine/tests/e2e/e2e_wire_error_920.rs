//! 9.2.0 — an engine error read as PostgreSQL 18.6's ErrorResponse carries
//! it, as an in-process client (spg-sqlx) reads it: a violation on a table
//! outside public names that table's schema, which the message itself does
//! not say. Expected values are PostgreSQL's (SCHEMA NAME sa, TABLE NAME t).

use spg_engine::Engine;
use spg_engine::error_fields::WireError;

#[test]
fn a_violation_carries_its_table_s_schema() {
    let mut e = Engine::new();
    for sql in [
        "CREATE SCHEMA sa",
        "CREATE TABLE sa.t (id int PRIMARY KEY)",
        "INSERT INTO sa.t VALUES (1)",
    ] {
        e.execute(sql).unwrap();
    }
    let err = e.execute("INSERT INTO sa.t VALUES (1)").unwrap_err();
    let w = WireError::of(&err);
    assert_eq!(
        (
            w.sqlstate.as_str(),
            w.message.as_str(),
            w.detail.as_deref(),
            w.fields.schema.as_deref(),
            w.fields.table.as_deref(),
            w.fields.constraint.as_deref(),
        ),
        (
            "23505",
            "duplicate key value violates unique constraint \"t_pkey\"",
            Some("Key (id)=(1) already exists."),
            Some("sa"),
            Some("t"),
            Some("t_pkey"),
        )
    );
}
