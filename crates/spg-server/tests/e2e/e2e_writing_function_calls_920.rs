//! 9.2.0 — a SELECT with no FROM calls a PL/pgSQL function whose body
//! writes: `SELECT addk(1)` inserts and answers the function's value, as
//! PostgreSQL 18.6 does. It was refused as `trigger function "addk" uses
//! an unsupported PL/pgSQL construct`. A failure leaves none of the
//! body's writes behind, an EXCEPTION block undoes its own, and a RETURN
//! inside a nested block reads that block's variables. Expected values
//! are PostgreSQL 18.6's.

use crate::e2e_array_type_oids_v7400::row_description;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

const FUNCTIONS: [&str; 6] = [
    "CREATE FUNCTION addk(n int) RETURNS int LANGUAGE plpgsql AS $$ \
     BEGIN INSERT INTO k VALUES (n, 'x'); RETURN n * 10; END $$",
    "CREATE FUNCTION addk2(int, text) RETURNS bigint LANGUAGE plpgsql AS $$ \
     DECLARE c int; BEGIN INSERT INTO k VALUES ($1, $2); SELECT count(*) INTO c FROM k; \
     RETURN c; END $$",
    "CREATE FUNCTION bad() RETURNS int LANGUAGE plpgsql AS $$ \
     BEGIN INSERT INTO k VALUES (99, 'bad'); RAISE EXCEPTION 'nope'; END $$",
    "CREATE FUNCTION caught() RETURNS text LANGUAGE plpgsql AS $$ BEGIN \
     BEGIN INSERT INTO k VALUES (98, 'c'); RAISE EXCEPTION 'x'; \
     EXCEPTION WHEN others THEN RETURN 'caught'; END; RETURN 'not'; END $$",
    "CREATE FUNCTION v() RETURNS void LANGUAGE plpgsql AS $$ \
     BEGIN UPDATE k SET note = 'v' WHERE id = 1; END $$",
    "CREATE FUNCTION nb() RETURNS int LANGUAGE plpgsql AS $$ \
     BEGIN DECLARE x int := 5; BEGIN RETURN x; END; END $$",
];

#[test]
fn a_select_with_no_from_runs_a_writing_function() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE k (id int, note text)");
    for sql in FUNCTIONS {
        ok(&mut s, sql);
    }
    let names: Vec<String> = row_description(&mut s, "SELECT addk(1)")
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    assert_eq!(names, ["addk"]);
    assert_eq!(one(&mut s, "SELECT addk2(2, 'two') AS c, 5 AS five"), "2|5");
    let msgs = query(&mut s, "SELECT bad()");
    let e = msgs.iter().find(|m| m.ty == b'E').expect("bad() fails");
    assert_eq!(field(&e.body, b'C').as_deref(), Some("P0001"));
    assert_eq!(field(&e.body, b'M').as_deref(), Some("nope"));
    assert_eq!(one(&mut s, "SELECT caught()"), "caught");
    ok(&mut s, "SELECT v()");
    assert_eq!(one(&mut s, "SELECT * FROM k ORDER BY id"), "1|v,2|two");
    ok(&mut s, "BEGIN");
    assert_eq!(one(&mut s, "SELECT addk(3)"), "30");
    ok(&mut s, "ROLLBACK");
    assert_eq!(one(&mut s, "SELECT count(*) FROM k"), "2");
    assert_eq!(one(&mut s, "SELECT pg_typeof(addk(4))"), "integer");
    assert_eq!(one(&mut s, "SELECT nb()"), "5");
    assert_eq!(one(&mut s, "SELECT nb() FROM k WHERE id = 1"), "5");
    assert_eq!(one(&mut s, "SELECT count(*) FROM k"), "3");
    // a function that does not write runs once, as it reads once
    ok(&mut s, "CREATE TABLE once (id int)");
    ok(
        &mut s,
        "CREATE FUNCTION cnt_once() RETURNS bigint LANGUAGE plpgsql AS $$ \
                DECLARE c bigint; BEGIN SELECT count(*) INTO c FROM once; RETURN c; END $$",
    );
    let scans = "SELECT seq_scan FROM pg_stat_user_tables WHERE relname = 'once'";
    assert_eq!(one(&mut s, scans), "0");
    assert_eq!(one(&mut s, "SELECT cnt_once()"), "0");
    assert_eq!(one(&mut s, scans), "1");
    child.kill().unwrap();
    child.wait().unwrap();
}
