//! 9.2.0 — a readonly statement reads as its connection's session does: a
//! search path or role set on the connection holds for the next query, as
//! on PostgreSQL 18.6. Such reads ran off a bare catalog snapshot, which
//! carries no session: the path set went unread, and a role set did not
//! restrict what the query could read.

use spg_sqlx::{SpgPool, SpgPoolExt};
use sqlx::Row;

#[tokio::test]
async fn a_read_follows_the_connection_s_settings() {
    let pool: SpgPool = SpgPool::connect_in_memory().await.unwrap();
    let mut conn = pool.acquire().await.unwrap();
    for sql in [
        "CREATE SCHEMA sa",
        "CREATE TABLE sa.tt (a int)",
        "INSERT INTO sa.tt VALUES (1)",
        "CREATE TABLE public.tt (a int)",
        "INSERT INTO public.tt VALUES (2)",
    ] {
        sqlx::query(sql).execute(&mut *conn).await.unwrap();
    }
    // the same statement, so a plan cached under one path is not reused
    // under the next
    for (path, want) in [("sa, public", 1), ("public", 2), ("sa, public", 1)] {
        sqlx::query(&format!("SET search_path = {path}"))
            .execute(&mut *conn)
            .await
            .unwrap();
        let row = sqlx::query("SELECT a FROM tt")
            .fetch_one(&mut *conn)
            .await
            .unwrap();
        assert_eq!(row.get::<i32, _>(0), want, "search_path = {path}");
    }
    for sql in ["CREATE ROLE rr", "SET ROLE rr"] {
        sqlx::query(sql).execute(&mut *conn).await.unwrap();
    }
    let e = sqlx::query("SELECT a FROM public.tt")
        .fetch_one(&mut *conn)
        .await
        .expect_err("a role without SELECT");
    let d = e.as_database_error().expect("a database error");
    assert_eq!(
        (d.code().as_deref(), d.message()),
        (Some("42501"), "permission denied for table tt")
    );
}

// a function, a domain and a sequence named bare resolve on the path set
// for this execution, the statement text unchanged
#[tokio::test]
async fn a_cached_statement_resolves_names_on_the_current_path() {
    let pool: SpgPool = SpgPool::connect_in_memory().await.unwrap();
    let mut conn = pool.acquire().await.unwrap();
    for sql in [
        "CREATE SCHEMA sa",
        "CREATE DOMAIN sa.pos AS int CHECK (value > 0)",
        "CREATE DOMAIN public.pos AS int CHECK (value > 10)",
        "CREATE FUNCTION sa.f() RETURNS int LANGUAGE sql AS 'select 1'",
        "CREATE FUNCTION public.f() RETURNS int LANGUAGE sql AS 'select 2'",
        "CREATE SEQUENCE sa.s START 100",
        "CREATE SEQUENCE public.s START 200",
    ] {
        sqlx::query(sql).execute(&mut *conn).await.unwrap();
    }
    for (path, want, small) in [
        ("sa, public", (1, 15, 100), Ok(5)),
        ("public", (2, 15, 200), Err("23514")),
        ("sa, public", (1, 15, 101), Ok(5)),
    ] {
        sqlx::query(&format!("SET search_path = {path}"))
            .execute(&mut *conn)
            .await
            .unwrap();
        let row = sqlx::query("SELECT f(), '15'::pos, nextval('s')")
            .fetch_one(&mut *conn)
            .await
            .unwrap();
        let got = (
            row.try_get_unchecked::<i32, _>(0).unwrap(),
            row.try_get_unchecked::<i32, _>(1).unwrap(),
            row.try_get_unchecked::<i64, _>(2).unwrap(),
        );
        assert_eq!(got, want, "search_path = {path}");
        let got = match sqlx::query("SELECT '5'::pos").fetch_one(&mut *conn).await {
            Ok(row) => Ok(row.try_get_unchecked::<i32, _>(0).unwrap()),
            Err(e) => Err(e.as_database_error().unwrap().code().unwrap().into_owned()),
        };
        assert_eq!(got, small.map_err(String::from), "search_path = {path}");
    }
}
