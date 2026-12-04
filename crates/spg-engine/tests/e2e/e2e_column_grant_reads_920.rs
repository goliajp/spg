//! 9.2.0 — a role granted SELECT on some columns of a table reads no other
//! column of it, however the query reaches it, as on PostgreSQL 18.6: a
//! whole-row reference (`x`, `row_to_json(x)`, `(x).secret`, `t::text`)
//! needs SELECT on the table, and a column read inside any expression is
//! checked. 9.1.0 handed the role every column through a whole-row
//! reference, and checked no column read inside an aggregate's ORDER BY,
//! a window, LIKE, IS NULL or COLLATE. Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

const DENIED: &str = "ERROR:  42501: permission denied for table ct";

#[test]
fn a_column_grant_reaches_no_other_column() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE ct (a int, secret text)",
        "INSERT INTO ct VALUES (1, 'hidden')",
        "CREATE ROLE cr LOGIN",
        "GRANT SELECT (a) ON ct TO cr",
        "SET ROLE cr",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    assert_eq!(run(&mut e, "SELECT a FROM ct"), "1");
    for sql in [
        "SELECT secret FROM ct",
        "SELECT * FROM ct",
        "SELECT x FROM ct x",
        "SELECT row_to_json(x) FROM ct x",
        "SELECT (x).secret FROM ct x",
        "SELECT to_jsonb(ct) FROM ct",
        "SELECT ct::text FROM ct",
        "SELECT count(*) FROM ct WHERE ct IS NOT NULL",
        "SELECT a FROM ct WHERE secret LIKE 'h%'",
        "SELECT a FROM ct WHERE secret IS NULL",
        "SELECT a FROM ct WHERE (secret COLLATE \"C\") = 'hidden'",
        "SELECT a, count(*) OVER (PARTITION BY secret) FROM ct",
        "SELECT string_agg(a::text, ',' ORDER BY secret) FROM ct",
        "SELECT a FROM ct WHERE secret IS DISTINCT FROM 'x'",
    ] {
        assert_eq!(run(&mut e, sql), DENIED, "{sql}");
    }
}

#[test]
fn a_subscriptions_connection_is_the_superusers_to_read() {
    let mut e = Engine::new();
    for sql in [
        "CREATE SUBSCRIPTION s9 CONNECTION 'host=up user=postgres password=secret123' PUBLICATION p WITH (copy_data = false)",
        "CREATE ROLE sr LOGIN",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    assert_eq!(
        run(&mut e, "SELECT subconninfo FROM pg_subscription"),
        "host=up user=postgres password=secret123"
    );
    assert_eq!(run(&mut e, "SET ROLE sr"), "");
    assert_eq!(run(&mut e, "SELECT subname FROM pg_subscription"), "s9");
    let denied = "ERROR:  42501: permission denied for table pg_subscription";
    for sql in [
        "SELECT subconninfo FROM pg_subscription",
        "SELECT * FROM pg_subscription",
        "SELECT s IS NOT NULL FROM pg_subscription s",
        "SELECT (s).subconninfo FROM pg_subscription s",
    ] {
        assert_eq!(run(&mut e, sql), denied, "{sql}");
    }
}
