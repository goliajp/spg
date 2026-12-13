//! 9.2.0 — a PL/pgSQL variable keeps its value and its type inside the
//! SQL a body runs, and a routine's `$n` is its argument.
//!
//! A variable or a trigger's `NEW` column was written into the statement
//! as a literal that kept only integers, floats, booleans and text: a
//! `numeric` went in as `Numeric { scaled: 250, scale: 2, kind: Finite }`
//! and a `date` as `Date(20516)`, and those strings were stored. A `bigint`
//! became an `integer`, a declaration was not converted to its type, and
//! `numeric(10,2)` and `int[]` declarations did not parse. Expected values
//! are PostgreSQL 18.6's for the same statements.

use std::net::TcpStream;

use crate::e2e_drop_column_920::{err, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

fn lines(s: &mut TcpStream, like: &str) -> Vec<String> {
    ok(
        s,
        &format!("SELECT v FROM lt WHERE v LIKE '{like}' ORDER BY v COLLATE \"C\""),
    )
}

#[test]
fn variables_reach_sql_with_their_values_and_types() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE lt (v text)");
    ok(
        &mut s,
        "DO $$ DECLARE b bigint := 5; d date := '2026-01-02'; n numeric := 1.50; \
         j jsonb := '{\"a\":1}'; x text := 'it''s'; r numeric(10,2) := 1.555; \
         a int[] := ARRAY[1,2]; c int DEFAULT 7; BEGIN \
         INSERT INTO lt VALUES ('v ' || pg_typeof(b)::text || '=' || b); \
         INSERT INTO lt VALUES ('v ' || pg_typeof(d)::text || '=' || d); \
         INSERT INTO lt VALUES ('v ' || pg_typeof(n)::text || '=' || n); \
         INSERT INTO lt VALUES ('v j=' || j::text); \
         INSERT INTO lt VALUES ('v ' || pg_typeof(x)::text || '=' || x); \
         INSERT INTO lt VALUES ('v r=' || r); \
         INSERT INTO lt VALUES ('v ' || pg_typeof(a)::text || '=' || a::text); \
         INSERT INTO lt VALUES ('v c=' || c); END $$",
    );
    assert_eq!(
        lines(&mut s, "v %"),
        [
            "v bigint=5",
            "v c=7",
            "v date=2026-01-02",
            "v integer[]={1,2}",
            "v j={\"a\": 1}",
            "v numeric=1.50",
            "v r=1.56",
            "v text=it's",
        ]
    );
    // a trigger's NEW columns
    for sql in [
        "CREATE TABLE tt (id int, n numeric, d date)",
        "CREATE FUNCTION trg() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN INSERT INTO lt \
         VALUES ('t ' || pg_typeof(NEW.n)::text || ' ' || NEW.n || ' ' || \
         pg_typeof(NEW.d)::text || ' ' || NEW.d); RETURN NEW; END $$",
        "CREATE TRIGGER tg BEFORE INSERT ON tt FOR EACH ROW EXECUTE FUNCTION trg()",
        "INSERT INTO tt VALUES (1, 2.50, '2026-03-04')",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(lines(&mut s, "t %"), ["t numeric 2.50 date 2026-03-04"]);
    // a procedure's arguments by position
    ok(
        &mut s,
        "CREATE PROCEDURE pnone(int, text) LANGUAGE plpgsql AS $$ BEGIN INSERT INTO lt \
         VALUES ('p ' || $1 || ' ' || $2); RAISE NOTICE 'got %', $1; END $$",
    );
    let msgs = query(&mut s, "CALL pnone(4, 'w')");
    let notice = msgs.iter().find(|m| m.ty == b'N').expect("a NOTICE");
    assert_eq!(field(&notice.body, b'M').as_deref(), Some("got 4"));
    assert_eq!(lines(&mut s, "p %"), ["p 4 w"]);
    // an error names the procedure by its signature
    ok(
        &mut s,
        "CREATE PROCEDURE perr(int, text) LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'bad'; \
         END $$",
    );
    assert_eq!(err(&mut s, "CALL perr(1, 'x')"), "P0001 bad");
    let msgs = query(&mut s, "CALL perr(1, 'x')");
    let e = msgs.iter().find(|m| m.ty == b'E').expect("an error");
    assert_eq!(
        field(&e.body, b'W').as_deref(),
        Some("PL/pgSQL function perr(integer,text) line 1 at RAISE")
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn plpgsql_array_var_init_keeps_the_integer_element_type() {
    let (child, mut s) = start(&unique_dir());
    let _child = crate::common::ChildGuard(child);
    ok(
        &mut s,
        "CREATE FUNCTION b5_slices() RETURNS integer[] LANGUAGE plpgsql AS $$ \
         DECLARE x integer[]; r integer[] := '{}'; BEGIN \
         FOREACH x SLICE 1 IN ARRAY ARRAY[[1,2],[3,4]] LOOP \
             r := array_append(r, x[2]); \
         END LOOP; RETURN r; END $$",
    );
    ok(
        &mut s,
        "CREATE FUNCTION append_after_null() RETURNS integer[] LANGUAGE plpgsql AS $$ \
         DECLARE r integer[] DEFAULT '{NULL}'; BEGIN \
         r := array_append(r, 2); RETURN r; END $$",
    );
    assert_eq!(ok(&mut s, "SELECT b5_slices()"), ["{2,4}"]);
    assert_eq!(ok(&mut s, "SELECT append_after_null()"), ["{NULL,2}"]);
}
