//! 9.2.0 — COPY FROM binds its relation once, not for each record.
//!
//! Each record ran an INSERT that looked the bare name up again, so a
//! BEFORE row trigger calling `set_config('search_path', 'nowhere', true)`
//! left the second record with `relation "d" does not exist`. PostgreSQL
//! 18.6 fills the relation the COPY named to the last record, in a
//! transaction block and outside one; expected values are its answers.

use std::net::TcpStream;

use crate::common;
use crate::e2e_copy_903::{ok, open, rows, run};

const MOVE_PATH: &str = "CREATE FUNCTION trg() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN \
     PERFORM set_config('search_path', 'nowhere', true); RETURN NEW; END$$";

fn server() -> (common::ChildGuard, TcpStream) {
    let dir = common::tmp_base().join(format!(
        "spg-e2e-copy-bound-{}-{}",
        std::process::id(),
        common::unique_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE TABLE d (id int)",
        "INSERT INTO public.d VALUES (1),(2),(3),(4),(5),(6),(7),(8)",
        MOVE_PATH,
        "CREATE TRIGGER tg BEFORE INSERT ON d FOR EACH ROW EXECUTE FUNCTION trg()",
    ] {
        ok(&mut s, sql);
    }
    (child, s)
}

fn copied(s: &mut TcpStream, sql: &str, input: &str) -> String {
    let r = run(s, sql, input);
    assert_eq!(r.error, None, "{sql}");
    r.tag.unwrap_or_default()
}

#[test]
fn a_trigger_that_moves_the_path_moves_no_record() {
    let (_child, mut s) = server();
    ok(&mut s, "BEGIN");
    assert_eq!(copied(&mut s, "COPY d FROM STDIN", "200\n201\n"), "COPY 2");
    assert_eq!(rows(&mut s, "SELECT count(*) FROM public.d"), "10\n");
    ok(&mut s, "ROLLBACK");
    assert_eq!(rows(&mut s, "SHOW search_path"), "\"$user\", public\n");
    // outside a block the trigger's setting lasts until the COPY ends
    assert_eq!(copied(&mut s, "COPY d FROM STDIN", "200\n201\n"), "COPY 2");
    assert_eq!(rows(&mut s, "SELECT count(*) FROM public.d"), "10\n");
    assert_eq!(rows(&mut s, "SHOW search_path"), "\"$user\", public\n");
}

#[test]
fn a_bare_name_in_another_schema_stays_bound() {
    let (_child, mut s) = server();
    for sql in [
        "CREATE SCHEMA s2",
        "CREATE TABLE s2.u (id int)",
        "CREATE TRIGGER tg BEFORE INSERT ON s2.u FOR EACH ROW EXECUTE FUNCTION trg()",
        "SET search_path = s2, public",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(copied(&mut s, "COPY u FROM STDIN", "1\n2\n3\n"), "COPY 3");
    assert_eq!(rows(&mut s, "SELECT count(*) FROM s2.u"), "3\n");
    assert_eq!(rows(&mut s, "SHOW search_path"), "s2, public\n");
    // the second record is read after the trigger moved the path; the
    // messages name the relation as the COPY wrote it
    let r = run(&mut s, "COPY u FROM STDIN", "4\nx\n");
    assert_eq!(
        (r.error.as_deref(), r.context.as_deref()),
        (
            Some("22P02: invalid input syntax for type integer: \"x\""),
            Some("COPY u, line 2, column id: \"x\"")
        )
    );
    ok(&mut s, "SET search_path = s2, public");
    let r = run(&mut s, "COPY nope FROM STDIN", "");
    assert_eq!(
        r.error.as_deref(),
        Some("42P01: relation \"nope\" does not exist")
    );
}

#[test]
fn a_temporary_table_still_shadows_its_namesake() {
    let (_child, mut s) = server();
    ok(&mut s, "CREATE TEMP TABLE d (id int, note text)");
    let tag = copied(&mut s, "COPY d FROM STDIN", "9\ttemp\n10\ttemp\n");
    assert_eq!(tag, "COPY 2");
    assert_eq!(rows(&mut s, "SELECT count(*) FROM pg_temp.d"), "2\n");
    assert_eq!(rows(&mut s, "SELECT count(*) FROM public.d"), "8\n");
}
