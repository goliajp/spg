//! 9.2.0 — a body this release stores, and the text an `EXECUTE` runs,
//! resolve `COLLATE` names and string escapes as PostgreSQL 18.6 does when
//! they run; only a body an older release stored keeps that release's
//! reading. Each expected value is what 18.6 sends for the same statement
//! over the simple protocol.

use std::net::TcpStream;

use crate::e2e_drop_column_920::{across_restarts, start};
use crate::e2e_pg_extended::{read_until_ready, send_query};
use crate::e2e_table_locks_920::{ok, unique_dir};

/// `CODE message P=position` of the error `sql` draws.
fn refused(s: &mut TcpStream, sql: &str) -> String {
    send_query(s, sql);
    let msgs = read_until_ready(s);
    let err = msgs
        .iter()
        .find(|m| m.ty == b'E')
        .unwrap_or_else(|| panic!("{sql}: no error"));
    let field = |code: u8| {
        err.body
            .split(|b| *b == 0)
            .find(|f| f.first() == Some(&code))
            .map(|f| String::from_utf8_lossy(&f[1..]).into_owned())
    };
    format!(
        "{} {} P={}",
        field(b'C').unwrap_or_default(),
        field(b'M').unwrap_or_default(),
        field(b'P').unwrap_or_else(|| "None".into())
    )
}

const NO_C: &str = "42704 collation \"c\" for encoding \"UTF8\" does not exist P=None";
const NO_DE: &str = "42704 collation \"de_DE.utf8\" for encoding \"UTF8\" does not exist P=None";
const NUL: &str = "22021 invalid byte sequence for encoding \"UTF8\": 0x00 P=None";

#[test]
fn the_text_execute_runs_is_read_as_a_clients_statement() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t(a text)",
        "INSERT INTO t VALUES ('b'), ('A')",
        "CREATE FUNCTION fx(q text) RETURNS text LANGUAGE plpgsql AS $$ DECLARE r text; \
         BEGIN EXECUTE q INTO r; RETURN r; END $$",
        "CREATE FUNCTION fq(q text) RETURNS SETOF text LANGUAGE plpgsql AS $$ \
         BEGIN RETURN QUERY EXECUTE q; END $$",
        "CREATE FUNCTION ff(q text) RETURNS text LANGUAGE plpgsql AS $$ DECLARE r record; \
         s text := ''; BEGIN FOR r IN EXECUTE q LOOP s := s || r.a; END LOOP; RETURN s; END $$",
        "CREATE FUNCTION fo(q text) RETURNS text LANGUAGE plpgsql AS $$ DECLARE c refcursor; \
         r text; BEGIN OPEN c FOR EXECUTE q; FETCH c INTO r; CLOSE c; RETURN r; END $$",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("DO $$ BEGIN EXECUTE 'SELECT E''\\000'''; END $$", NUL),
        (
            "DO $$ BEGIN EXECUTE 'SELECT E''\\u0000'''; END $$",
            "42601 invalid Unicode escape value at or near \"\\u0000\" P=None",
        ),
        (
            "DO $$ BEGIN EXECUTE 'SELECT U&''\\0000'''; END $$",
            "42601 invalid Unicode escape value P=None",
        ),
        ("DO $$ BEGIN EXECUTE 'SELECT ''a'' COLLATE c'; END $$", NO_C),
        (
            "DO $$ BEGIN EXECUTE 'SELECT ''a'' COLLATE \"de_DE.utf8\"'; END $$",
            NO_DE,
        ),
        ("SELECT fx('SELECT ''a'' COLLATE c')", NO_C),
        ("SELECT fx('SELECT ''a'' COLLATE \"de_DE.utf8\"')", NO_DE),
        ("SELECT fx('SELECT E''\\000''')", NUL),
        ("SELECT * FROM fq('SELECT a COLLATE c FROM t')", NO_C),
        ("SELECT * FROM fq('SELECT E''\\000''')", NUL),
        (
            "SELECT ff('SELECT a COLLATE \"de_DE.utf8\" AS a FROM t')",
            NO_DE,
        ),
        ("SELECT ff('SELECT E''\\000'' AS a')", NUL),
        ("SELECT fo('SELECT ''a'' COLLATE c')", NO_C),
        ("SELECT fo('SELECT E''\\000''')", NUL),
    ] {
        assert_eq!(refused(&mut s, sql), want, "{sql}");
    }
    assert_eq!(ok(&mut s, "SELECT fx('SELECT ''a'' COLLATE \"C\"')"), ["a"]);
    assert_eq!(
        ok(
            &mut s,
            "SELECT * FROM fq('SELECT a COLLATE \"C\" FROM t ORDER BY 1')"
        ),
        ["A", "b"]
    );
    assert_eq!(
        ok(
            &mut s,
            "SELECT ff('SELECT a COLLATE \"C\" AS a FROM t ORDER BY 1')"
        ),
        ["Ab"]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_body_this_release_stored_resolves_its_names_when_it_runs() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t(a text)",
        "INSERT INTO t VALUES ('b'), ('A')",
        // PL/pgSQL bodies are not analysed at CREATE, as in PostgreSQL
        "CREATE FUNCTION fp() RETURNS text LANGUAGE plpgsql AS $$ \
         BEGIN RETURN 'a' COLLATE c; END $$",
        "CREATE FUNCTION fp2() RETURNS text LANGUAGE plpgsql AS $$ \
         BEGIN RETURN (SELECT min(a COLLATE \"de_DE.utf8\") FROM t); END $$",
        "CREATE PROCEDURE pp() LANGUAGE plpgsql AS $$ \
         BEGIN PERFORM 'a' COLLATE \"de_DE.utf8\"; END $$",
        "CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS $$ \
         BEGIN NEW.a := NEW.a COLLATE c; RETURN NEW; END $$",
        "CREATE TABLE t2(a text)",
        "CREATE TRIGGER tt BEFORE INSERT ON t2 FOR EACH ROW EXECUTE FUNCTION tf()",
        // nor SQL bodies with check_function_bodies off
        "SET check_function_bodies = off",
        "CREATE FUNCTION fs() RETURNS text LANGUAGE sql AS $$ SELECT 'a' COLLATE c $$",
        "CREATE PROCEDURE ps() LANGUAGE sql AS $$ SELECT 'a' COLLATE c $$",
        "RESET check_function_bodies",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        for (sql, want) in [
            ("SELECT fp()", NO_C),
            ("SELECT fp2()", NO_DE),
            ("CALL pp()", NO_DE),
            ("SELECT fs()", NO_C),
            ("CALL ps()", NO_C),
            ("INSERT INTO t2 VALUES ('z')", NO_C),
        ] {
            assert_eq!(refused(s, sql), want, "{sql}");
        }
    });
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_string_escape_to_nul_in_a_routine_body_is_refused_at_create() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in [
        (
            "CREATE FUNCTION n1() RETURNS text LANGUAGE sql AS $$ SELECT E'\\u0000' $$",
            "42601 invalid Unicode escape value at or near \"\\u0000\" P=63",
        ),
        (
            "CREATE FUNCTION n2() RETURNS text LANGUAGE sql AS $$ SELECT U&'\\0000' $$",
            "42601 invalid Unicode escape value P=64",
        ),
        (
            "CREATE FUNCTION n3() RETURNS text LANGUAGE plpgsql AS $$ \
             BEGIN RETURN E'\\u0000'; END $$",
            "42601 invalid Unicode escape value at or near \"\\u0000\" P=73",
        ),
        (
            "CREATE FUNCTION n4() RETURNS text LANGUAGE plpgsql AS $$ \
             BEGIN RETURN U&'\\0000'; END $$",
            "42601 invalid Unicode escape value P=74",
        ),
        (
            "CREATE FUNCTION n5() RETURNS text LANGUAGE sql AS $$ SELECT E'\\000' $$",
            NUL,
        ),
        (
            "CREATE FUNCTION n6() RETURNS text LANGUAGE plpgsql AS $$ \
             BEGIN RETURN E'\\x00'; END $$",
            NUL,
        ),
        (
            "CREATE FUNCTION n7() RETURNS text LANGUAGE sql AS $$ SELECT E'\\U00000000' $$",
            "42601 invalid Unicode escape value at or near \"\\U00000000\" P=63",
        ),
        (
            "CREATE FUNCTION n8() RETURNS text LANGUAGE sql AS $$ SELECT U&'\\+000000' $$",
            "42601 invalid Unicode escape value P=64",
        ),
    ] {
        assert_eq!(refused(&mut s, sql), want, "{sql}");
    }
    assert!(
        ok(
            &mut s,
            "SELECT proname FROM pg_proc WHERE proname ~ '^n[0-9]'"
        )
        .is_empty()
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
