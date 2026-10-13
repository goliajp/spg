//! 9.2.0 — a PL/pgSQL query that names a variable bare where a column it
//! can see has the same name is refused as ambiguous, 42702, as on
//! PostgreSQL 18.6, with the query and the position of the bare name;
//! SPG read the variable and answered with its value. Statements before
//! it run, as they do on PG, and a qualified name or one no column has is
//! not ambiguous. RETURNS TABLE's columns are variables too.

use crate::e2e_copy_903::{ok, rows, run};
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_variable_a_column_shadows_is_ambiguous() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (a int, b text)",
        "INSERT INTO t VALUES (1, 'x'), (2, 'y')",
        "CREATE FUNCTION am1() RETURNS TABLE (a int) LANGUAGE plpgsql AS $$ \
         BEGIN RETURN QUERY SELECT a FROM t; END $$",
        "CREATE FUNCTION am2() RETURNS TABLE (a int) LANGUAGE plpgsql AS $$ \
         BEGIN RETURN QUERY SELECT t.a FROM t ORDER BY 1; END $$",
        "CREATE FUNCTION amx() RETURNS int LANGUAGE plpgsql AS $$ DECLARE a int := 0; \
         n int; BEGIN SELECT count(*) INTO n FROM t WHERE a > 0; RETURN n; END $$",
        "CREATE TABLE u (k int)",
        "CREATE FUNCTION tgf() RETURNS trigger LANGUAGE plpgsql AS $$ DECLARE a int := 0; \
         n int; BEGIN SELECT count(*) INTO n FROM t WHERE a > 0; RETURN NEW; END $$",
        "CREATE TRIGGER tg BEFORE INSERT ON u FOR EACH ROW EXECUTE FUNCTION tgf()",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(rows(&mut s, "SELECT * FROM am2()"), "1\n2\n");
    let block = |body: &str| format!("DO $$ DECLARE a int := 1; n int; BEGIN {body}; END $$");
    let at = |kind: &str| format!("PL/pgSQL function inline_code_block line 1 at {kind}");
    let counted = "SELECT count(*)        FROM t WHERE a > 0";
    for (sql, name, q, p, context) in [
        (
            String::from("SELECT amx()"),
            "a",
            counted,
            37,
            String::from("PL/pgSQL function amx() line 1 at SQL statement"),
        ),
        (
            String::from("INSERT INTO u VALUES (1)"),
            "a",
            counted,
            37,
            String::from("PL/pgSQL function tgf() line 1 at SQL statement"),
        ),
        (
            block("SELECT count(*) INTO n FROM (SELECT a FROM t) s"),
            "a",
            "SELECT count(*)        FROM (SELECT a FROM t) s",
            37,
            at("SQL statement"),
        ),
        (
            String::from("SELECT * FROM am1()"),
            "a",
            "SELECT a FROM t",
            8,
            String::from("PL/pgSQL function am1() line 1 at RETURN QUERY"),
        ),
        (
            block("SELECT count(*) INTO n FROM t WHERE t.a = a"),
            "a",
            "SELECT count(*)        FROM t WHERE t.a = a",
            43,
            at("SQL statement"),
        ),
        (
            block("UPDATE t SET b = 'z' WHERE a = 1"),
            "a",
            "UPDATE t SET b = 'z' WHERE a = 1",
            28,
            at("SQL statement"),
        ),
        (
            String::from(
                "DO $$ DECLARE b text := 'k'; BEGIN UPDATE t SET b = b WHERE t.a = 1; END $$",
            ),
            "b",
            "UPDATE t SET b = b WHERE t.a = 1",
            18,
            at("SQL statement"),
        ),
        (
            block("SELECT a INTO n FROM (SELECT 5 AS a) s"),
            "a",
            "SELECT a        FROM (SELECT 5 AS a) s",
            8,
            at("SQL statement"),
        ),
        (
            block("IF EXISTS (SELECT 1 FROM t WHERE a = 1) THEN RAISE NOTICE 'y'; END IF"),
            "a",
            "EXISTS (SELECT 1 FROM t WHERE a = 1)",
            31,
            at("IF"),
        ),
        (
            block("SELECT count(*) INTO n FROM t ORDER BY a"),
            "a",
            "SELECT count(*)        FROM t ORDER BY a",
            40,
            at("SQL statement"),
        ),
        (
            block("PERFORM a FROM t"),
            "a",
            "SELECT a FROM t",
            8,
            at("PERFORM"),
        ),
        (
            String::from(
                "DO $$ DECLARE a int := 1; r record; BEGIN FOR r IN SELECT a FROM t LOOP \
                 END LOOP; END $$",
            ),
            "a",
            "SELECT a FROM t",
            8,
            at("FOR over SELECT rows"),
        ),
        (
            block("DELETE FROM t WHERE a = 99"),
            "a",
            "DELETE FROM t WHERE a = 99",
            21,
            at("SQL statement"),
        ),
        (
            block("INSERT INTO t (a, b) SELECT a, 'w' FROM t"),
            "a",
            "INSERT INTO t (a, b) SELECT a, 'w' FROM t",
            29,
            at("SQL statement"),
        ),
        (
            block("n := (SELECT count(*) FROM t WHERE a > 0)"),
            "a",
            "n := (SELECT count(*) FROM t WHERE a > 0)",
            36,
            at("assignment"),
        ),
    ] {
        let msgs = query(&mut s, &sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(&sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some("42702"), "{sql}");
        let message = format!("column reference \"{name}\" is ambiguous");
        assert_eq!(field(&e.body, b'M'), Some(message), "{sql}");
        let detail = "It could refer to either a PL/pgSQL variable or a table column.";
        assert_eq!(field(&e.body, b'D').as_deref(), Some(detail), "{sql}");
        assert_eq!(field(&e.body, b'q').as_deref(), Some(q), "{sql}");
        assert_eq!(field(&e.body, b'p'), Some(p.to_string()), "{sql}");
        assert_eq!(field(&e.body, b'W'), Some(context), "{sql}");
    }
    // what is not ambiguous runs, and what came before an ambiguous one ran
    for (body, said) in [
        ("SELECT count(*) INTO n FROM t WHERE a = c", "1"),
        ("SELECT count(*) INTO n FROM t x WHERE x.a = 1", "1"),
    ] {
        let sql =
            format!("DO $$ DECLARE c int := 1; n int; BEGIN {body}; RAISE NOTICE '%', n; END $$");
        let r = run(&mut s, &sql, "");
        assert_eq!((r.error, r.notices), (None, alloc_vec(said)), "{body}");
    }
    ok(
        &mut s,
        "DO $$ DECLARE a int := 1; BEGIN INSERT INTO t VALUES (a + 10, 'q'); END $$",
    );
    let r = run(
        &mut s,
        "DO $$ DECLARE a int := 1; BEGIN RAISE NOTICE 'before'; PERFORM 1 FROM t WHERE a = 1; END $$",
        "",
    );
    assert_eq!(r.notices, ["before"]);
    assert_eq!(
        r.error.as_deref(),
        Some("42702: column reference \"a\" is ambiguous")
    );
    assert_eq!(rows(&mut s, "SELECT a FROM t ORDER BY a"), "1\n2\n11\n");
    child.kill().unwrap();
    child.wait().unwrap();
}

fn alloc_vec(s: &str) -> Vec<String> {
    vec![String::from(s)]
}
