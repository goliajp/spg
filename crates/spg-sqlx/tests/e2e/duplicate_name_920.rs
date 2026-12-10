//! 9.2.0 — a read-only statement over an embedded connection is prepared
//! and run on a snapshot of the catalog; a FROM name given twice at one
//! level is refused there as PostgreSQL 18.6 refuses it, with 42712. The
//! snapshot path answered the cross product.

use spg_sqlx::{SpgPool, SpgPoolExt};

#[tokio::test]
async fn a_name_given_twice_is_refused_on_the_snapshot_path() {
    let pool: SpgPool = SpgPool::connect_in_memory().await.unwrap();
    let mut conn = pool.acquire().await.unwrap();
    for sql in [
        "CREATE TABLE t (v int)",
        "CREATE TABLE u (v int)",
        "INSERT INTO t VALUES (1), (2)",
    ] {
        sqlx::query(sql).execute(&mut *conn).await.unwrap();
    }
    for (sql, name) in [
        ("SELECT count(*) FROM t, t", "t"),
        ("SELECT count(*) FROM t a, u a", "a"),
        ("SELECT (SELECT count(*) FROM u, u)", "u"),
    ] {
        let e = sqlx::query(sql).fetch_all(&mut *conn).await.expect_err(sql);
        let d = e.as_database_error().expect("a database error");
        assert_eq!(d.code().as_deref(), Some("42712"), "{sql}");
        let want = format!("table name \"{name}\" specified more than once");
        assert_eq!(d.message(), want, "{sql}");
    }
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM t, t AS t2")
        .fetch_one(&mut *conn)
        .await
        .unwrap();
    assert_eq!(n, 4);
}
