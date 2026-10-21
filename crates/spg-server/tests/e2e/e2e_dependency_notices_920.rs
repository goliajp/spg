//! 9.2.0 — what a DROP ... CASCADE says it took, and how a domain's
//! refusal names the domain, as PostgreSQL 18.6 words them: the foreign
//! keys a dropped table loses are listed with the views it takes, in the
//! order they were made, and a domain the search path reaches is named
//! bare while the error's fields still carry its schema. SPG said nothing
//! of the constraints, and named every domain outside public with its
//! schema.

use crate::e2e_collations_920::notices;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_cascade_names_the_constraints_it_drops() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let n = |m: &str, d: &str| (m.to_string(), d.to_string());
    for sql in [
        "CREATE TABLE p (id int PRIMARY KEY)",
        "CREATE TABLE c (pid int REFERENCES p)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        notices(&mut s, "DROP TABLE p CASCADE"),
        [n("drop cascades to constraint c_pid_fkey on table c", "")]
    );
    for sql in [
        "CREATE TABLE p (id int PRIMARY KEY)",
        "CREATE VIEW vp AS SELECT id FROM p",
        "CREATE TABLE c2 (pid int REFERENCES p)",
        "CREATE VIEW vp2 AS SELECT id FROM p",
        "CREATE SCHEMA sa",
        "CREATE TABLE sa.c (pid int REFERENCES p)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        notices(&mut s, "DROP TABLE p CASCADE"),
        [n(
            "drop cascades to 4 other objects",
            "drop cascades to view vp\n\
             drop cascades to constraint c2_pid_fkey on table c2\n\
             drop cascades to view vp2\n\
             drop cascades to constraint c_pid_fkey on table sa.c"
        )]
    );
    let _ = child.kill();
}

#[test]
fn a_domain_is_named_as_the_path_shows_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA sa",
        "CREATE DOMAIN sa.pos AS int CHECK (VALUE > 0)",
        "CREATE SCHEMA \"Odd\"",
        "CREATE DOMAIN \"Odd\".\"Dm\" AS int CHECK (VALUE > 0)",
    ] {
        ok(&mut s, sql);
    }
    let refusal = |s: &mut std::net::TcpStream, sql: &str| {
        let msgs = query(s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect("an error");
        let get = |c| field(&e.body, c).unwrap_or_default();
        (get(b'M'), get(b's'), get(b'd'))
    };
    let want = |m: &str, s: &str, d: &str| (m.to_string(), s.to_string(), d.to_string());
    assert_eq!(
        refusal(&mut s, "SELECT (-1)::sa.pos"),
        want(
            "value for domain sa.pos violates check constraint \"pos_check\"",
            "sa",
            "pos"
        )
    );
    ok(&mut s, "SET search_path = sa");
    assert_eq!(
        refusal(&mut s, "SELECT (-1)::pos"),
        want(
            "value for domain pos violates check constraint \"pos_check\"",
            "sa",
            "pos"
        )
    );
    assert_eq!(
        refusal(&mut s, "SELECT (-1)::\"Odd\".\"Dm\""),
        want(
            "value for domain \"Odd\".\"Dm\" violates check constraint \"Dm_check\"",
            "Odd",
            "Dm"
        )
    );
    let _ = child.kill();
}
