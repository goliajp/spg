//! 9.2.0 — what a PL/pgSQL function called from a query raises reaches the
//! client, as on PostgreSQL 18.6: `RAISE NOTICE` once a call, the notices
//! before an exception ahead of its error, and `client_min_messages`
//! deciding which levels go. SPG dropped every one.

use crate::e2e_collations_920::notices;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

fn texts(v: Vec<(String, String)>) -> Vec<String> {
    v.into_iter().map(|(m, _)| m).collect()
}

#[test]
fn a_function_in_a_query_raises_its_notices() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE FUNCTION fz(x int) RETURNS int LANGUAGE plpgsql \
         AS $$ BEGIN RAISE NOTICE 'hi %', x; RETURN x; END $$",
        "CREATE FUNCTION fw() RETURNS int LANGUAGE plpgsql AS $$ BEGIN \
         RAISE WARNING 'careful'; RAISE INFO 'info'; RAISE DEBUG 'dbg'; RETURN 0; END $$",
        "CREATE FUNCTION fe() RETURNS int LANGUAGE plpgsql \
         AS $$ BEGIN RAISE NOTICE 'before'; RAISE EXCEPTION 'boom'; END $$",
        "CREATE FUNCTION fs() RETURNS SETOF int LANGUAGE plpgsql \
         AS $$ BEGIN RAISE NOTICE 'set'; RETURN NEXT 1; RETURN NEXT 2; END $$",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(texts(notices(&mut s, "SELECT fz(1)")), ["hi 1"]);
    assert_eq!(
        texts(notices(&mut s, "SELECT fz(n) FROM generate_series(1, 3) n")),
        ["hi 1", "hi 2", "hi 3"]
    );
    assert_eq!(texts(notices(&mut s, "SELECT fw()")), ["careful", "info"]);
    assert_eq!(texts(notices(&mut s, "SELECT * FROM fs()")), ["set"]);
    // the notice before the exception comes once, ahead of the error
    let msgs = query(&mut s, "SELECT fe()");
    let kinds: Vec<(u8, String)> = msgs
        .iter()
        .filter(|m| matches!(m.ty, b'N' | b'E'))
        .map(|m| (m.ty, field(&m.body, b'M').unwrap_or_default()))
        .collect();
    assert_eq!(
        kinds,
        [(b'N', String::from("before")), (b'E', String::from("boom"))]
    );
    ok(&mut s, "SET client_min_messages = warning");
    assert_eq!(texts(notices(&mut s, "SELECT fz(9)")), Vec::<String>::new());
    assert_eq!(texts(notices(&mut s, "SELECT fw()")), ["careful", "info"]);
    ok(&mut s, "RESET client_min_messages");
    assert_eq!(one(&mut s, "SELECT fz(4)"), "4");
    child.kill().unwrap();
    child.wait().unwrap();
}
