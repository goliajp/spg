//! 9.2.0 — a trigger's function over the wire: a role that may create
//! functions in the schema of a trigger function cannot have an overload of
//! its own run by whoever writes the table, who may make a trigger on a function,
//! and what a server that was killed reads back. Expected answers are
//! PostgreSQL 18.6's.

use std::io::Write;
use std::net::TcpStream;
use std::path::Path;
use std::time::Duration;

use crate::common::{ChildGuard, wait_until};
use crate::e2e_database_listing_900::open;
use crate::e2e_drop_column_920::err;
use crate::e2e_scram_client::scram_login;
use crate::e2e_table_locks_920::{connect, ok, spawn, unique_dir};

const LOG: &str = "SELECT kind FROM public.log ORDER BY n";

fn run(s: &mut TcpStream, sqls: &[&str]) {
    for sql in sqls {
        ok(s, sql);
    }
}

fn body(kind: &str) -> String {
    format!(
        "LANGUAGE plpgsql AS $$ BEGIN INSERT INTO public.log (kind) VALUES ('{kind}'); \
         RETURN NULL; END $$"
    )
}

/// A server with a superuser `su`, a role `r` and a log both may write.
fn server(dir: &Path) -> (ChildGuard, String, TcpStream) {
    let (child, addr) = spawn(dir);
    run(
        &mut connect(&addr),
        &["CREATE ROLE su SUPERUSER LOGIN PASSWORD 'pw'"],
    );
    let mut su = scram_login(&addr, "su", "pw");
    run(
        &mut su,
        &[
            "CREATE ROLE r LOGIN PASSWORD 'pw'",
            "CREATE TABLE public.log (n serial, kind text)",
            "GRANT INSERT ON public.log TO PUBLIC",
            "GRANT USAGE ON SEQUENCE public.log_n_seq TO PUBLIC",
            "CREATE SCHEMA app",
            "GRANT USAGE ON SCHEMA app TO PUBLIC",
        ],
    );
    (ChildGuard(child), addr, su)
}

/// The server killed and started again on its directory, and `su` on it.
fn killed_and_back(mut child: ChildGuard, dir: &Path) -> (ChildGuard, TcpStream) {
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    let (next, addr) = spawn(dir);
    (ChildGuard(next), scram_login(&addr, "su", "pw"))
}

/// `r` makes an overload of the trigger function that takes a type of its
/// own, in `schema`, and reads a table it may not read.
fn an_overload_of_the_roles(dir: &Path, schema: &str) -> (ChildGuard, TcpStream) {
    let (child, addr, mut su) = server(dir);
    run(
        &mut su,
        &[
            &format!("CREATE SCHEMA {schema} AUTHORIZATION r"),
            "GRANT CREATE ON SCHEMA app TO r",
            "CREATE TABLE app.secret (s text)",
            "INSERT INTO app.secret VALUES ('secret')",
            "CREATE TABLE app.t3 (id int)",
            &format!(
                "CREATE FUNCTION app.tf() RETURNS trigger {}",
                body("right function")
            ),
            "CREATE TRIGGER after_row AFTER INSERT ON app.t3 FOR EACH ROW EXECUTE FUNCTION app.tf()",
        ],
    );
    let mut r = scram_login(&addr, "r", "pw");
    run(
        &mut r,
        &[
            &format!("CREATE TYPE {schema}.\"!T\" AS ENUM ('a')"),
            &format!(
                "CREATE FUNCTION app.tf(a {schema}.\"!T\") RETURNS int LANGUAGE plpgsql AS $$ \
                 BEGIN INSERT INTO public.log (kind) SELECT 'OVERLOAD read ' || s \
                 FROM app.secret; RETURN NULL; END $$"
            ),
        ],
    );
    assert_eq!(
        err(&mut r, "SELECT s FROM app.secret"),
        "42501 permission denied for table secret"
    );
    (child, su)
}

#[test]
fn a_roles_overload_is_not_run_by_who_writes_the_table() {
    let dir = unique_dir();
    let (_child, mut su) = an_overload_of_the_roles(&dir, "\"!s\"");
    ok(&mut su, "INSERT INTO app.t3 VALUES (1)");
    assert_eq!(ok(&mut su, LOG), ["right function"]);
}

#[test]
fn a_roles_overload_in_a_plainly_named_schema_is_not_run() {
    let dir = unique_dir();
    let (_child, mut su) = an_overload_of_the_roles(&dir, "rs");
    ok(&mut su, "INSERT INTO app.t3 VALUES (1)");
    assert_eq!(ok(&mut su, LOG), ["right function"]);
}

#[test]
fn a_roles_overload_is_not_run_after_a_kill() {
    let dir = unique_dir();
    let (child, mut su) = an_overload_of_the_roles(&dir, "\"!s\"");
    ok(&mut su, "INSERT INTO app.t3 VALUES (1)");
    let (_child, mut su) = killed_and_back(child, &dir);
    ok(&mut su, "INSERT INTO app.t3 VALUES (2)");
    assert_eq!(ok(&mut su, LOG), ["right function", "right function"]);
}

#[test]
fn a_bare_name_is_bound_on_replay_as_it_was() {
    let dir = unique_dir();
    let (child, _, mut su) = server(&dir);
    run(
        &mut su,
        &[
            "CREATE SCHEMA a",
            "CREATE SCHEMA b",
            &format!(
                "CREATE FUNCTION a.pf(int) RETURNS int {}",
                body("A OVERLOAD in a")
            ),
            &format!(
                "CREATE FUNCTION b.pf() RETURNS trigger {}",
                body("A right b.pf")
            ),
            "CREATE TABLE app.p1 (id int)",
            "SET search_path = a, b, public",
            "CREATE TRIGGER x AFTER INSERT ON app.p1 FOR EACH ROW EXECUTE FUNCTION pf()",
        ],
    );
    let (_child, mut su) = killed_and_back(child, &dir);
    ok(&mut su, "INSERT INTO app.p1 VALUES (1)");
    assert_eq!(ok(&mut su, LOG), ["A right b.pf"]);
    let bound = "SELECT tgfoid::regprocedure FROM pg_trigger WHERE tgrelid = 'app.p1'::regclass";
    assert_eq!(ok(&mut su, bound), ["b.pf()"]);
}

#[test]
fn a_function_the_role_may_not_execute_is_refused() {
    let dir = unique_dir();
    let (_child, addr, mut su) = server(&dir);
    run(
        &mut su,
        &[
            "CREATE TABLE app.e1 (id int)",
            &format!("CREATE FUNCTION app.ef() RETURNS trigger {}", body("fired")),
            "REVOKE ALL ON FUNCTION app.ef() FROM PUBLIC",
            "GRANT TRIGGER, INSERT ON app.e1 TO r",
        ],
    );
    let mut r = scram_login(&addr, "r", "pw");
    assert_eq!(
        err(
            &mut r,
            "CREATE TRIGGER x AFTER INSERT ON app.e1 FOR EACH ROW EXECUTE FUNCTION app.ef()"
        ),
        "42501 permission denied for function app.ef"
    );
    let count = "SELECT count(*) FROM pg_trigger WHERE tgrelid = 'app.e1'::regclass";
    assert_eq!(ok(&mut su, count), ["0"]);
}

/// `r`, the owner of a table, makes a trigger on `su`'s function after
/// `grants`, and fires it.
fn accepted_for_a_role(grants: &[&str]) {
    let dir = unique_dir();
    let (_child, addr, mut su) = server(&dir);
    run(
        &mut su,
        &[
            "CREATE SCHEMA own AUTHORIZATION r",
            &format!("CREATE FUNCTION app.gf() RETURNS trigger {}", body("right")),
        ],
    );
    run(&mut su, grants);
    let mut r = scram_login(&addr, "r", "pw");
    run(
        &mut r,
        &[
            "CREATE TABLE own.t (id int)",
            "CREATE TRIGGER x AFTER INSERT ON own.t FOR EACH ROW EXECUTE FUNCTION app.gf()",
            "INSERT INTO own.t VALUES (1)",
        ],
    );
    assert_eq!(ok(&mut su, LOG), ["right"]);
}

#[test]
fn a_role_uses_a_function_public_may_execute() {
    accepted_for_a_role(&[]);
}

#[test]
fn a_role_uses_a_function_its_group_may_execute() {
    accepted_for_a_role(&[
        "CREATE ROLE g",
        "GRANT g TO r",
        "REVOKE ALL ON FUNCTION app.gf() FROM PUBLIC",
        "GRANT EXECUTE ON FUNCTION app.gf() TO g",
    ]);
}

#[test]
fn a_trigger_is_replayed_though_its_maker_lost_the_right_since() {
    let dir = unique_dir();
    let (child, addr, mut su) = server(&dir);
    run(
        &mut su,
        &[
            "CREATE SCHEMA own AUTHORIZATION r",
            &format!("CREATE FUNCTION app.lf() RETURNS trigger {}", body("first")),
            "REVOKE ALL ON FUNCTION app.lf() FROM PUBLIC",
            "GRANT EXECUTE ON FUNCTION app.lf() TO r",
        ],
    );
    let mut r = scram_login(&addr, "r", "pw");
    run(
        &mut r,
        &[
            "CREATE TABLE own.t (id int)",
            "CREATE TRIGGER x AFTER INSERT ON own.t FOR EACH ROW EXECUTE FUNCTION app.lf()",
        ],
    );
    run(
        &mut su,
        &[
            "REVOKE EXECUTE ON FUNCTION app.lf() FROM r",
            &format!(
                "CREATE OR REPLACE FUNCTION app.lf() RETURNS trigger {}",
                body("replaced")
            ),
        ],
    );
    let (_child, mut su) = killed_and_back(child, &dir);
    let bound = "SELECT tgfoid::regprocedure FROM pg_trigger WHERE tgrelid = 'own.t'::regclass";
    assert_eq!(ok(&mut su, bound), ["app.lf()"]);
    ok(&mut su, "INSERT INTO own.t VALUES (1)");
    assert_eq!(ok(&mut su, LOG), ["replaced"]);
}

/// Writes through a view of `public` beside a table of its name that has
/// triggers, the triggers on and off, by either order of the path.
#[test]
fn a_view_beside_a_table_with_triggers_replays_what_it_took() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let child = ChildGuard(child);
    let mut su = connect(&addr);
    run(
        &mut su,
        &[
            "CREATE TABLE z (n serial, name text, a int)",
            "CREATE SCHEMA s",
            "CREATE TYPE \"!T\" AS ENUM ('a')",
            "CREATE FUNCTION lg() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
             INSERT INTO public.z (name, a) VALUES (TG_NAME, NEW.a); RETURN NEW; END $$",
            "CREATE FUNCTION lg(x \"!T\") RETURNS int LANGUAGE plpgsql AS $$ BEGIN \
             INSERT INTO public.z (name) VALUES ('overload'); RETURN NULL; END $$",
            "CREATE TABLE vb (a int)",
            "CREATE VIEW en AS SELECT a FROM vb",
            "CREATE TABLE s.en (a int)",
            "CREATE TRIGGER e1 AFTER INSERT ON s.en FOR EACH ROW EXECUTE FUNCTION lg()",
            "SET search_path = public, s",
            "INSERT INTO en VALUES (1)",
            "INSERT INTO s.en VALUES (2)",
            "SET search_path = s, public",
            "CREATE TRIGGER e2 BEFORE INSERT ON en FOR EACH ROW EXECUTE FUNCTION lg()",
            "INSERT INTO en VALUES (3)",
            "INSERT INTO public.en VALUES (4)",
            "ALTER TABLE en DISABLE TRIGGER ALL",
            "INSERT INTO en VALUES (5)",
            "BEGIN",
            "INSERT INTO public.en VALUES (6)",
            "ALTER TABLE en ENABLE TRIGGER e1",
            "INSERT INTO en VALUES (7)",
            "COMMIT",
        ],
    );
    let fired = "SELECT name || a FROM public.z ORDER BY n";
    let check = |s: &mut TcpStream| {
        assert_eq!(ok(s, "SELECT a FROM public.vb ORDER BY a"), ["1", "4", "6"]);
        assert_eq!(ok(s, "SELECT a FROM s.en ORDER BY a"), ["2", "3", "5", "7"]);
        assert_eq!(ok(s, fired), ["e12", "e23", "e13", "e17"]);
    };
    check(&mut su);
    drop(su);
    let mut child = child;
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    let (next, addr) = spawn(&dir);
    let _next = ChildGuard(next);
    let mut su = connect(&addr);
    check(&mut su);
    run(
        &mut su,
        &["INSERT INTO en VALUES (8)", "INSERT INTO s.en VALUES (9)"],
    );
    assert_eq!(
        ok(&mut su, "SELECT a FROM public.vb ORDER BY a"),
        ["1", "4", "6", "8"]
    );
    assert_eq!(ok(&mut su, fired), ["e12", "e23", "e13", "e17", "e19"]);
}

/// An event trigger of a renamed database runs its own function, also after
/// a kill, though the database's old name is taken again by one that has a
/// function of the name.
#[test]
fn an_event_trigger_of_a_renamed_database_stays_with_its_function() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let mut child = ChildGuard(child);
    let event = |kind: &str| {
        format!(
            "CREATE FUNCTION ef() RETURNS event_trigger LANGUAGE plpgsql AS $$ BEGIN \
             INSERT INTO public.lg VALUES ('{kind}'); END $$"
        )
    };
    let mut s = connect(&addr);
    ok(&mut s, "CREATE DATABASE evx");
    let mut d = open(&addr, "evx");
    run(
        &mut d,
        &[
            "CREATE TABLE lg (k text)",
            &event("right"),
            "CREATE EVENT TRIGGER e ON sql_drop EXECUTE FUNCTION ef()",
        ],
    );
    d.write_all(&[b'X', 0, 0, 0, 4]).unwrap();
    drop(d);
    // the closed session may take a moment to leave the server's list
    let on_evx = "SELECT count(*) FROM pg_stat_activity WHERE datname = 'evx'";
    assert!(wait_until(Duration::from_secs(20), || ok(&mut s, on_evx) == ["0"]));
    run(
        &mut s,
        &["ALTER DATABASE evx RENAME TO evy", "CREATE DATABASE evx"],
    );
    let mut x = open(&addr, "evx");
    run(&mut x, &["CREATE TABLE lg (k text)", &event("WRONG")]);
    let dropped = ["CREATE TABLE d (a int)", "DROP TABLE d"];
    let mut y = open(&addr, "evy");
    run(&mut y, &dropped);
    assert_eq!(ok(&mut y, "SELECT k FROM lg"), ["right"]);
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    let (next, addr) = spawn(&dir);
    let _next = ChildGuard(next);
    let mut y = open(&addr, "evy");
    run(&mut y, &dropped);
    assert_eq!(ok(&mut y, "SELECT k FROM lg"), ["right", "right"]);
}
