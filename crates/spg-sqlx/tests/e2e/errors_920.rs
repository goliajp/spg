//! 9.2.0 — an engine error reaches sqlx as a PostgreSQL server's would:
//! its SQLSTATE, message, constraint and table, so `is_unique_violation()`
//! and friends answer as they do against `sqlx::Postgres`. The driver gave
//! every error the kind `Other`, no code, and a variant name for message.
//! Expected values are PostgreSQL 18.6's.

use spg_sqlx::{SpgConnection, SpgPool, SpgPoolExt};
use sqlx::error::ErrorKind;

async fn refusal(
    conn: &mut SpgConnection,
    sql: &str,
) -> (String, String, Option<String>, Option<String>, ErrorKind) {
    let e = sqlx::query(sql).execute(&mut *conn).await.expect_err(sql);
    let d = e.as_database_error().expect("a database error");
    (
        d.code().expect("a code").into_owned(),
        d.message().to_string(),
        d.constraint().map(String::from),
        d.table().map(String::from),
        d.kind(),
    )
}

#[tokio::test]
async fn a_constraint_violation_carries_its_code_constraint_and_table() {
    let pool: SpgPool = SpgPool::connect_in_memory().await.unwrap();
    // one connection: the search path set below is its own
    let mut conn = pool.acquire().await.unwrap();
    for sql in [
        "CREATE TABLE p (id int PRIMARY KEY, n int NOT NULL, c int CHECK (c > 0))",
        "CREATE TABLE ch (pid int REFERENCES p)",
        "INSERT INTO p VALUES (1, 1, 1)",
    ] {
        sqlx::query(sql).execute(&mut *conn).await.unwrap();
    }
    let s = |v: &str| Some(String::from(v));
    assert_eq!(
        refusal(&mut conn, "INSERT INTO p VALUES (1, 1, 1)").await,
        (
            "23505".into(),
            "duplicate key value violates unique constraint \"p_pkey\"".into(),
            s("p_pkey"),
            s("p"),
            ErrorKind::UniqueViolation
        )
    );
    // sqlx shows a database error by its message, as for PostgreSQL's
    let shown = sqlx::query("INSERT INTO p VALUES (1, 1, 1)")
        .execute(&mut *conn)
        .await
        .expect_err("a duplicate")
        .to_string();
    assert_eq!(
        shown,
        "error returned from database: duplicate key value violates unique constraint \"p_pkey\""
    );
    assert_eq!(
        refusal(&mut conn, "INSERT INTO ch VALUES (9)").await,
        (
            "23503".into(),
            "insert or update on table \"ch\" violates foreign key constraint \"ch_pid_fkey\""
                .into(),
            s("ch_pid_fkey"),
            s("ch"),
            ErrorKind::ForeignKeyViolation
        )
    );
    assert_eq!(
        refusal(&mut conn, "INSERT INTO p VALUES (2, NULL, 1)").await,
        (
            "23502".into(),
            "null value in column \"n\" of relation \"p\" violates not-null constraint".into(),
            None,
            s("p"),
            ErrorKind::NotNullViolation
        )
    );
    assert_eq!(
        refusal(&mut conn, "INSERT INTO p VALUES (3, 1, -1)").await,
        (
            "23514".into(),
            "new row for relation \"p\" violates check constraint \"p_c_check\"".into(),
            s("p_c_check"),
            s("p"),
            ErrorKind::CheckViolation
        )
    );
    // a domain the path reaches is named bare, its schema in a field
    for sql in [
        "CREATE SCHEMA sa",
        "CREATE DOMAIN sa.pos AS int CHECK (VALUE > 0)",
        "SET search_path = sa, public",
    ] {
        sqlx::query(sql).execute(&mut *conn).await.unwrap();
    }
    assert_eq!(
        refusal(&mut conn, "SELECT (-1)::pos").await,
        (
            "23514".into(),
            "value for domain pos violates check constraint \"pos_check\"".into(),
            s("pos_check"),
            None,
            ErrorKind::CheckViolation
        )
    );
}
