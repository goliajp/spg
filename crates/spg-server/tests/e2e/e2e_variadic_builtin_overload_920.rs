//! 9.2.0 — a user function named as a VARIADIC built-in is called only where
//! PostgreSQL 18.6 resolves the call to it.
//!
//! A VARIADIC built-in took part in the choice with the one argument its
//! array is, so `jsonb_extract_path(j, 'a', 'b')` ran a user's
//! `jsonb_extract_path(jsonb, text, text)` and `num_nulls(1::bigint, NULL)`
//! a user's `num_nulls(int, int)`, which no bigint reaches. Expected values
//! are PostgreSQL 18.6's.
//!
//! A variable, parameter or argument that is NULL keeps its declared type
//! for the choice, and a log an older build wrote still replays a call it
//! ran as the built-in where this build refuses the call as ambiguous.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

const J: &str = r#"'{"a":{"b":7}}'::jsonb"#;

fn create(s: &mut std::net::TcpStream, signature: &str, answer: &str) {
    ok(
        s,
        &format!("CREATE FUNCTION {signature} LANGUAGE sql AS $$ SELECT {answer} $$"),
    );
}

#[test]
fn a_variadic_builtin_competes_with_a_user_function_of_its_name() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (signature, answer) in [
        (
            "jsonb_extract_path(jsonb, text, text) RETURNS jsonb",
            "'\"user3\"'::jsonb",
        ),
        ("num_nulls(int, int) RETURNS text", "'user2'"),
        ("num_nonnulls(int) RETURNS text", "'u1'"),
        ("concat(int, int) RETURNS text", "'uconcat'"),
        ("format(text, bigint) RETURNS text", "'ufmt'"),
        (
            "jsonb_extract_path_text(jsonb, varchar, varchar) RETURNS text",
            "'uvarchar'",
        ),
        ("int4multirange(int4range, int4range) RETURNS text", "'umr'"),
        ("jsonb_set(jsonb, text[], jsonb) RETURNS text", "'uset'"),
    ] {
        create(&mut s, signature, answer);
    }
    for (call, want) in [
        (format!("jsonb_extract_path({J}, 'a', 'b')"), "7"),
        (
            format!("jsonb_extract_path({J}, 'a'::text, 'b'::text)"),
            "7",
        ),
        (format!("jsonb_extract_path({J}, 'a')"), r#"{"b": 7}"#),
        ("num_nulls(1::bigint, NULL)".into(), "1"),
        ("num_nulls(1, NULL)".into(), "user2"),
        ("num_nulls(1, NULL, 3)".into(), "1"),
        ("num_nonnulls(1)".into(), "u1"),
        ("num_nonnulls(1::bigint)".into(), "1"),
        ("concat(1, 2)".into(), "uconcat"),
        ("concat(1::bigint, 2)".into(), "12"),
        ("concat(1, 2, 3)".into(), "123"),
        ("format('%s', 1::bigint)".into(), "ufmt"),
        ("format('%s', 1.5)".into(), "1.5"),
        (format!("jsonb_extract_path_text({J}, 'a', 'b')"), "7"),
        (
            format!("jsonb_extract_path_text({J}, 'a'::varchar, 'b'::varchar)"),
            "uvarchar",
        ),
        (
            "int4multirange(int4range(1,2), int4range(3,4))".into(),
            "{[1,2),[3,4)}",
        ),
        // a built-in takes a call by its defaults too
        (
            "jsonb_set('{\"a\":1}'::jsonb, '{a}'::text[], '2'::jsonb)".into(),
            r#"{"a": 2}"#,
        ),
    ] {
        assert_eq!(one(&mut s, &format!("SELECT {call}")), want, "{call}");
    }
    // neither is the better choice
    for call in [
        "num_nonnulls(1::smallint)",
        "num_nonnulls(NULL)",
        "concat('a', 'b')",
        "format('%s', 1)",
    ] {
        let e = err(&mut s, &format!("SELECT {call}"));
        assert!(e.contains("42725") && e.contains("is not unique"), "{e}");
    }
    // over columns, in a view and in a body
    for sql in [
        "CREATE TABLE t (j jsonb, k text, v varchar, b bigint, i int)",
        "INSERT INTO t VALUES ('{\"a\":{\"b\":7}}', 'a', 'b', 1, 2)",
        "CREATE VIEW vw AS SELECT num_nonnulls(b) x, num_nonnulls(i) y, \
         jsonb_extract_path_text(j, k, k) z, jsonb_extract_path_text(j, v, v) w FROM t",
        "CREATE FUNCTION sf(a int, b bigint) RETURNS text LANGUAGE sql AS \
         $$ SELECT num_nonnulls(a) || num_nonnulls(b)::text $$",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT * FROM vw", "1|u1|NULL|uvarchar"),
        (
            "SELECT string_agg(attname || ' ' || atttypid::regtype, ',' ORDER BY attnum) \
             FROM pg_attribute WHERE attrelid = 'vw'::regclass AND attnum > 0",
            "x integer,y text,z text,w text",
        ),
        ("SELECT count(*) FROM t WHERE num_nonnulls(i) = 'u1'", "1"),
        ("SELECT count(*) FROM t WHERE num_nonnulls(b) = 1", "1"),
        ("SELECT sf(1, 2)", "u11"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn user_variadics_compete_with_a_variadic_builtin() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (signature, answer) in [
        (
            "jsonb_extract_path(jsonb, VARIADIC int[]) RETURNS text",
            "'uint'",
        ),
        ("f_v(VARIADIC numeric[]) RETURNS text", "'numeric'"),
        ("f_v(int, int) RETURNS text", "'int'"),
        ("f_v(VARIADIC text[]) RETURNS text", "'text'"),
        ("g_v(VARIADIC numeric[]) RETURNS text", "'numeric'"),
        ("g_v(int, int) RETURNS text", "'int'"),
    ] {
        create(&mut s, signature, answer);
    }
    let j = r#"'{"a":[5,6]}'::jsonb"#;
    for (call, want) in [
        (format!("jsonb_extract_path({j}, 1, 2)"), "uint"),
        (format!("jsonb_extract_path({j}, 'a', '1')"), "6"),
        (
            format!("jsonb_extract_path({j}, VARIADIC ARRAY['a','1'])"),
            "6",
        ),
        (
            format!("jsonb_extract_path({j}, VARIADIC ARRAY[1,2])"),
            "uint",
        ),
        ("f_v(1, 2)".into(), "int"),
        ("f_v(1, 2.5)".into(), "numeric"),
        ("f_v('a', 'b')".into(), "text"),
    ] {
        assert_eq!(one(&mut s, &format!("SELECT {call}")), want, "{call}");
    }
    // the refusal is at the call it is about, the literal's at the literal
    for (sql, code, position) in [
        ("SELECT g_v(1, 2), g_v('a', 'b')", "42725", "19"),
        ("SELECT f_v('a', 2)", "22P02", "12"),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some(code), "{sql}");
        assert_eq!(field(&e.body, b'P').as_deref(), Some(position), "{sql}");
        assert_eq!(field(&e.body, b'W'), None, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_body_a_constraint_and_a_dump_choose_the_same_one() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    create(&mut s, "num_nonnulls(int) RETURNS text IMMUTABLE", "'u1'");
    create(&mut s, "abs(text) RETURNS text", "'uabs'");
    for sql in [
        "CREATE TABLE t (b bigint, i int, k text)",
        "INSERT INTO t VALUES (1, 2, 'x')",
        "CREATE VIEW vw AS SELECT num_nonnulls(b) x, num_nonnulls(i) y, abs(i) z, abs(k) w FROM t",
        // over the rows already there
        "ALTER TABLE t ADD CONSTRAINT c CHECK (num_nonnulls(i) = 'u1' AND num_nonnulls(b) = 1)",
        "CREATE TABLE tl (i int, n text)",
        "CREATE FUNCTION trf() RETURNS trigger LANGUAGE plpgsql AS $$ \
         DECLARE d text := num_nonnulls(1); BEGIN IF num_nonnulls(new.i) = 'u1' THEN \
         new.n := d || num_nonnulls(new.i::bigint)::text; END IF; RETURN new; END $$",
        "CREATE TRIGGER tr BEFORE INSERT ON tl FOR EACH ROW EXECUTE FUNCTION trf()",
        "INSERT INTO tl VALUES (5, '')",
        "CREATE FUNCTION pf(a int, b bigint) RETURNS text LANGUAGE plpgsql AS $$ \
         DECLARE o text := ''; BEGIN FOR n IN 1..2 LOOP \
         CONTINUE WHEN num_nonnulls(n) = 'zz'; o := o || num_nonnulls(n); END LOOP; \
         RETURN o || num_nonnulls(a) || num_nonnulls(b)::text || abs(b)::text || abs('q'::text); \
         END $$",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT * FROM vw", "1|u1|2|uabs"),
        ("SELECT n FROM tl", "u11"),
        ("SELECT pf(1, 2)", "u1u1u112uabs"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    // what a dump reads, with no schema on the path
    ok(&mut s, "SET search_path = ''");
    let squeezed = "SELECT regexp_replace(pg_get_viewdef('public.vw'::regclass), '\\s+', ' ', 'g')";
    assert_eq!(
        one(&mut s, squeezed).trim(),
        "SELECT num_nonnulls(b) AS x, public.num_nonnulls(i) AS y, abs(i) AS z, \
         public.abs(k) AS w FROM public.t;"
    );
    assert_eq!(one(&mut s, "SELECT * FROM public.vw"), "1|u1|2|uabs");
    ok(&mut s, "RESET search_path");
    // the view follows the function it calls
    ok(
        &mut s,
        "ALTER FUNCTION num_nonnulls(int) RENAME TO other_name",
    );
    assert_eq!(one(&mut s, "SELECT * FROM vw"), "1|u1|2|uabs");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn pg_proc_lists_every_variadic_builtin() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in [
        ("SELECT count(*) FROM pg_proc WHERE provariadic <> 0", "37"),
        (
            "SELECT oid::regprocedure || ' ' || provariadic::regtype FROM pg_proc WHERE oid = 4282",
            "int4multirange(int4range[]) int4range",
        ),
        (
            "SELECT 3782::oid::regprocedure::text",
            "pg_logical_slot_get_changes(name,pg_lsn,integer,text[])",
        ),
        (
            "SELECT 'int4multirange(int4range[])'::regprocedure::oid",
            "4282",
        ),
        (
            "SELECT concat_ws(' ', proname, prokind, provolatile, proparallel, proisstrict, \
             obj_description(oid, 'pg_proc')) FROM pg_proc WHERE oid = 3986",
            "rank a i s f rank of hypothetical row",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_null_of_a_declared_type_picks_the_overload() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    create(&mut s, "num_nulls(int, int) RETURNS text", "'user nn'");
    for sql in [
        "CREATE FUNCTION v_ret(i int) RETURNS text LANGUAGE plpgsql AS \
         $$ BEGIN RETURN num_nulls(i, i); END $$",
        "CREATE FUNCTION v_into(i int) RETURNS text LANGUAGE plpgsql AS \
         $$ DECLARE r text; BEGIN SELECT num_nulls(i, i) INTO r; RETURN r; END $$",
        "CREATE FUNCTION v_big(i bigint) RETURNS text LANGUAGE plpgsql AS \
         $$ BEGIN RETURN num_nulls(i, i); END $$",
        "CREATE FUNCTION v_sql(i int) RETURNS text LANGUAGE sql AS \
         $$ SELECT num_nulls(i, i)::text $$",
        "PREPARE pp(int) AS SELECT num_nulls($1, $1)::text",
        "PREPARE pq(bigint) AS SELECT num_nulls($1, $1)::text",
    ] {
        ok(&mut s, sql);
    }
    // a variable, a parameter and an argument keep their declared type
    // when NULL; a bigint reaches only the built-in
    for (sql, want) in [
        ("SELECT v_ret(NULL), v_ret(3)", "user nn|user nn"),
        ("SELECT v_into(NULL), v_into(3)", "user nn|user nn"),
        ("SELECT v_big(NULL)", "2"),
        ("SELECT v_sql(NULL), v_sql(3)", "user nn|user nn"),
        ("EXECUTE pp(NULL)", "user nn"),
        ("EXECUTE pp(3)", "user nn"),
        ("EXECUTE pq(NULL)", "2"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    // a NULL written in the call has no type
    let e = err(&mut s, "SELECT num_nulls(NULL, NULL)");
    assert!(e.contains("42725") && e.contains("is not unique"), "{e}");
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A v3 auto-commit SQL record, as builds before this one logged a
/// statement: `[len | v3 flags][crc32(type || sql)][type][sql]`.
pub(crate) fn auto_commit_record(sql: &str) -> Vec<u8> {
    let mut tagged = vec![0x01];
    tagged.extend_from_slice(sql.as_bytes());
    let mut out = (u32::try_from(sql.len()).unwrap() | 0xC000_0000)
        .to_le_bytes()
        .to_vec();
    out.extend_from_slice(&spg_crypto::crc32::crc32(&tagged).to_le_bytes());
    out.extend_from_slice(&tagged);
    out
}

#[test]
fn a_log_an_older_build_wrote_keeps_its_rows() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE k (a int, note text)");
    create(&mut s, "num_nulls(int, int) RETURNS text", "'user nn'");
    child.kill().unwrap();
    child.wait().unwrap();
    // 9.1.0 committed these running the built-in; the call fits both
    // functions equally, which this build refuses when it analyses it
    let mut log = Vec::new();
    for sql in [
        "INSERT INTO k VALUES (1, num_nulls(NULL, NULL)::text)",
        "INSERT INTO k SELECT 2, num_nulls(NULL, NULL)::text",
    ] {
        log.extend(auto_commit_record(sql));
    }
    crate::common::append_to_wal(&dir.join("d.wal"), &log);
    let (mut child, mut s) = start(&dir);
    assert_eq!(
        one(&mut s, "SELECT a || ':' || note FROM k ORDER BY a"),
        "1:2,2:2"
    );
    // a statement a client sends is refused as before
    let e = err(
        &mut s,
        "INSERT INTO k VALUES (3, num_nulls(NULL, NULL)::text)",
    );
    assert!(e.contains("42725") && e.contains("is not unique"), "{e}");
    child.kill().unwrap();
    child.wait().unwrap();
}
