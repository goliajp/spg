//! A user function named after a clock keyword: PostgreSQL 18.6 calls it
//! for the quoted call `"current_date"()` from anywhere on the search path
//! (`pg_catalog` has no such function), while the keyword `current_date`
//! stays the date even with the function's schema ahead of `pg_catalog`.
//! SPG answered the date to the quoted call, and with `public` ahead of
//! `pg_catalog` it answered the user function to the keyword.

use std::net::TcpStream;

use crate::common;
use crate::e2e_error_position_900::{open, query, run};

/// The one column of the one row `sql` answers.
fn value(s: &mut TcpStream, sql: &str) -> String {
    let msgs = query(s, sql);
    assert!(!msgs.iter().any(|m| m.ty == b'E'), "{sql}: refused");
    let rows: Vec<_> = msgs.iter().filter(|m| m.ty == b'D').collect();
    assert_eq!(rows.len(), 1, "{sql}");
    let len = i32::from_be_bytes(rows[0].body[2..6].try_into().unwrap()) as usize;
    String::from_utf8_lossy(&rows[0].body[6..6 + len]).into_owned()
}

#[test]
fn a_clock_keyword_and_a_function_of_its_name_answer_apart() {
    let dir = common::tmp_base().join(format!(
        "spg-e2e-clock-keyword-fn-{}-{}",
        std::process::id(),
        common::unique_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(
        &mut s,
        "CREATE FUNCTION \"current_date\"() RETURNS int LANGUAGE sql AS 'select 42'",
    );
    run(
        &mut s,
        "CREATE FUNCTION \"localtime\"() RETURNS text LANGUAGE sql AS $$select 'lt'$$",
    );
    run(
        &mut s,
        "CREATE FUNCTION now() RETURNS int LANGUAGE sql AS 'select 7'",
    );
    for (sql, want) in [
        ("SELECT \"current_date\"()", "42"),
        ("SELECT \"localtime\"()", "lt"),
        ("SELECT public.\"current_date\"()", "42"),
        ("SELECT pg_typeof(current_date)::text", "date"),
        ("SELECT pg_typeof(now())::text", "timestamp with time zone"),
    ] {
        assert_eq!(value(&mut s, sql), want, "{sql}");
    }
    run(&mut s, "SET search_path = public, pg_catalog");
    for (sql, want) in [
        ("SELECT pg_typeof(current_date)::text", "date"),
        ("SELECT (current_date = current_date)::text", "true"),
        ("SELECT now()", "7"),
        ("SELECT \"current_date\"()", "42"),
    ] {
        assert_eq!(value(&mut s, sql), want, "{sql}");
    }
}
