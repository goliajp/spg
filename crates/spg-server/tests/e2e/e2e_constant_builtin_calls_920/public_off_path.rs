//! `public.` written out names its relation when the search path leaves
//! `public` out. Every statement was run on PostgreSQL 18.6; its answers are
//! the expectations.

use std::net::TcpStream;

use crate::common::ChildGuard;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{PgMessage, at, field, query, read_until_ready, send_msg};
use crate::e2e_table_locks_920::{ok, unique_dir};

fn off_public() -> (ChildGuard, TcpStream) {
    let (child, mut s) = start(&unique_dir());
    ok(&mut s, "CREATE TABLE ej (x text, n int)");
    ok(&mut s, "INSERT INTO ej VALUES ('here', 1)");
    ok(&mut s, "CREATE VIEW v AS SELECT x FROM ej");
    ok(&mut s, "CREATE TABLE ck (k int PRIMARY KEY, n int)");
    ok(&mut s, "CREATE VIEW cv AS SELECT k, n FROM ck");
    ok(&mut s, "CREATE SCHEMA other");
    ok(&mut s, "SET search_path TO other");
    (ChildGuard(child), s)
}

fn parse(s: &mut TcpStream, sql: &str) {
    send_msg(s, b'P', &[b"\0", sql.as_bytes(), b"\0\0\0"].concat());
}

/// SQLSTATE, message and position of the refusal in `msgs`.
fn refusal(msgs: &[PgMessage]) -> Option<[String; 3]> {
    let e = msgs.iter().find(|m| m.ty == b'E')?;
    Some(b"CMP".map(|code| field(&e.body, code).unwrap_or_default()))
}

#[test]
fn a_call_over_it_is_refused_in_place() {
    let (_guard, mut s) = off_public();
    let mut wrong = Vec::new();
    for sql in [
        "SELECT length(1) FROM public.v",
        "SELECT length(1) FROM public.ej",
        "SELECT x FROM public.ej WHERE EXISTS (SELECT length(1) FROM public.v)",
        "UPDATE public.ej SET n = length(1) FROM public.v",
        "UPDATE public.ej SET n = (SELECT length(1) FROM public.v)",
        "DELETE FROM public.ej USING public.v WHERE length(1) = 1",
        "DELETE FROM public.ej WHERE EXISTS (SELECT length(1) FROM public.v)",
        "UPDATE public.v SET x = length(1)",
        "UPDATE public.v SET x = 'a' RETURNING length(1)",
        "DELETE FROM public.v WHERE length(1) = 1",
        "DELETE FROM public.v RETURNING length(1)",
        "INSERT INTO public.v VALUES ('a') RETURNING length(1)",
        "INSERT INTO public.cv VALUES (1, 1) ON CONFLICT (k) DO UPDATE SET n = length(1)",
    ] {
        let gone = "function length(integer) does not exist";
        let expected = Some(["42883".into(), gone.into(), at(sql, "length")]);
        let run = refusal(&query(&mut s, sql));
        parse(&mut s, sql);
        send_msg(&mut s, b'S', &[]);
        let parsed = refusal(&read_until_ready(&mut s));
        if run != expected || parsed != expected {
            wrong.push(format!("{sql}: run {run:?}, parsed {parsed:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn one_missing_there_is_refused_first() {
    let (_guard, mut s) = off_public();
    for (sql, name) in [
        (
            "UPDATE public.ej SET n = length(1) FROM public.nosuch",
            "public.nosuch",
        ),
        ("SELECT length(1) FROM v", "v"),
    ] {
        let gone = format!("relation \"{name}\" does not exist");
        let position = (sql.rfind(name).unwrap() + 1).to_string();
        let expected = Some(["42P01".into(), gone, position]);
        assert_eq!(refusal(&query(&mut s, sql)), expected, "{sql}");
    }
}

#[test]
fn a_view_there_is_prepared_and_read() {
    let (_guard, mut s) = off_public();
    ok(&mut s, "BEGIN");
    parse(&mut s, "SELECT x FROM public.v");
    send_msg(&mut s, b'B', &[0; 8]);
    send_msg(&mut s, b'E', &[0; 5]);
    send_msg(&mut s, b'S', &[]);
    let msgs = read_until_ready(&mut s);
    assert_eq!(refusal(&msgs), None);
    let rows: Vec<_> = msgs.iter().filter(|m| m.ty == b'D').collect();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].body.ends_with(b"here"));
}

/// The target's own columns are read off the path as well: each is refused
/// over a table without rows.
#[test]
fn the_columns_of_a_target_there_are_typed() {
    let (_guard, mut s) = off_public();
    ok(&mut s, "CREATE TABLE public.z (a int, b int)");
    let mut wrong = Vec::new();
    for (sql, code, message, at) in [
        (
            "UPDATE public.z SET a = 1 WHERE length(b) = 1",
            "42883",
            "function length(integer) does not exist",
            "33",
        ),
        (
            "DELETE FROM public.z WHERE length(b) = 1",
            "42883",
            "function length(integer) does not exist",
            "28",
        ),
        (
            "UPDATE public.z SET a = 1 RETURNING length(b)",
            "42883",
            "function length(integer) does not exist",
            "37",
        ),
        (
            "UPDATE public.z SET a = nope",
            "42703",
            "column \"nope\" does not exist",
            "25",
        ),
    ] {
        let answer = refusal(&query(&mut s, sql));
        if answer != Some([code.into(), message.into(), at.into()]) {
            wrong.push(format!("{sql}: {answer:?}"));
        }
    }
    for body in [
        "UPDATE public.z SET a = lpad(a, b)",
        "DELETE FROM public.z WHERE lpad(a, b) IS NOT NULL",
    ] {
        let sql = format!("CREATE PROCEDURE lpad(n int, w int) LANGUAGE sql AS $$ {body} $$");
        let answer = refusal(&query(&mut s, &sql)).map(|[code, message, _]| (code, message));
        let own = "lpad(integer, integer) is a procedure";
        if answer != Some(("42809".into(), own.into())) {
            wrong.push(format!("{sql}: {answer:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    ok(
        &mut s,
        "UPDATE public.ej SET n = n + 1 WHERE x = 'here' RETURNING n",
    );
    ok(
        &mut s,
        "DELETE FROM public.ej WHERE length(x) = 4 RETURNING n",
    );
}
