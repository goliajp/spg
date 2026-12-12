//! 9.2.0 — COPY FROM binds its relation once, not for each record.
//!
//! Each record ran an INSERT that looked the bare name up again, so a
//! BEFORE row trigger calling `set_config('search_path', 'nowhere', true)`
//! left the second record with `relation "d" does not exist`. PostgreSQL
//! 18.6 fills the relation the COPY named to the last record, in a
//! transaction block and outside one, and a server-side file COPY fires
//! its closing AFTER statement trigger on that relation when the COPY
//! ends. For a table in public, which the moved path no longer reaches,
//! the statement triggers, the transition table and the INSERT privilege
//! check stay on it too. Expected values are PostgreSQL's answers.

use std::net::TcpStream;

use crate::common;
use crate::e2e_copy_903::{ok, open, rows, run};

const MOVE_PATH: &str = "CREATE FUNCTION trg() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN \
     PERFORM set_config('search_path', 'nowhere', true); RETURN NEW; END$$";

/// Logs each statement trigger that fires, with the table it fired on.
const LOG: &str = "CREATE FUNCTION lg() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN \
     INSERT INTO public.lg VALUES (TG_TABLE_SCHEMA || '.' || TG_TABLE_NAME || ' ' || TG_WHEN \
     || ' ' || TG_OP || ' ' || TG_LEVEL); RETURN NULL; END$$";

fn bare_server() -> (common::ChildGuard, TcpStream, std::path::PathBuf) {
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
    for sql in ["CREATE TABLE public.lg (msg text)", LOG] {
        ok(&mut s, sql);
    }
    (child, s, dir)
}

fn server() -> (common::ChildGuard, TcpStream) {
    let (child, mut s, _) = bare_server();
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

#[test]
fn a_file_copy_fires_on_the_table_it_bound() {
    let (_child, mut s, dir) = bare_server();
    let file = dir.join("u.txt");
    std::fs::write(&file, "1\n2\n3\n").unwrap();
    for sql in [
        "CREATE SCHEMA s2",
        "CREATE TABLE s2.u (id int)",
        "CREATE TABLE public.u (id int)",
        "CREATE FUNCTION mv() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN \
         PERFORM set_config('search_path', 'public', true); RETURN NEW; END$$",
        "CREATE TRIGGER mv BEFORE INSERT ON s2.u FOR EACH ROW EXECUTE FUNCTION mv()",
        "CREATE TRIGGER la AFTER INSERT ON s2.u FOR EACH STATEMENT EXECUTE FUNCTION lg()",
        "CREATE TRIGGER lb AFTER INSERT ON public.u FOR EACH STATEMENT EXECUTE FUNCTION lg()",
        "SET search_path = s2, public",
        "BEGIN",
    ] {
        ok(&mut s, sql);
    }
    let copy = format!("COPY u FROM '{}'", file.display());
    assert_eq!(copied(&mut s, &copy, ""), "COPY 3");
    assert_eq!(rows(&mut s, "SHOW search_path"), "public\n");
    let fired = "s2.u AFTER INSERT STATEMENT\n";
    assert_eq!(rows(&mut s, "SELECT msg FROM public.lg"), fired);
    let counts = "SELECT (SELECT count(*) FROM s2.u), (SELECT count(*) FROM public.u)";
    assert_eq!(rows(&mut s, counts), "3|0\n");
    ok(&mut s, "COMMIT");
    // outside a block: the path is restored, the rows land in s2.u again
    ok(&mut s, "SET search_path = s2, public");
    ok(&mut s, "TRUNCATE public.lg");
    assert_eq!(copied(&mut s, &copy, ""), "COPY 3");
    assert_eq!(rows(&mut s, "SHOW search_path"), "s2, public\n");
    assert_eq!(rows(&mut s, "SELECT msg FROM public.lg"), fired);
    assert_eq!(rows(&mut s, counts), "6|0\n");
}

#[test]
fn a_moved_path_fires_the_bound_public_tables_triggers() {
    let (_child, mut s, dir) = bare_server();
    let file = dir.join("d.txt");
    std::fs::write(&file, "1\n2\n3\n").unwrap();
    for sql in [
        "CREATE SCHEMA s3",
        "CREATE TABLE public.d (id int)",
        "CREATE TABLE s3.d (id int)",
        "CREATE FUNCTION mv() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN \
         PERFORM set_config('search_path', 's3', true); RETURN NEW; END$$",
        "CREATE FUNCTION ln() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN \
         INSERT INTO public.lg SELECT TG_TABLE_SCHEMA || '.' || TG_TABLE_NAME || ' new ' \
         || coalesce(string_agg(id::text, ',' ORDER BY id), '-') FROM nt; RETURN NULL; END$$",
        "CREATE TRIGGER mv BEFORE INSERT ON public.d FOR EACH ROW EXECUTE FUNCTION mv()",
        "CREATE TRIGGER la AFTER INSERT ON public.d FOR EACH STATEMENT EXECUTE FUNCTION lg()",
        "CREATE TRIGGER lab BEFORE INSERT ON public.d FOR EACH STATEMENT EXECUTE FUNCTION lg()",
        "CREATE TRIGGER lt AFTER INSERT ON public.d REFERENCING NEW TABLE AS nt \
         FOR EACH STATEMENT EXECUTE FUNCTION ln()",
        "CREATE TRIGGER lb AFTER INSERT ON s3.d FOR EACH STATEMENT EXECUTE FUNCTION lg()",
        "CREATE TRIGGER lbb BEFORE INSERT ON s3.d FOR EACH STATEMENT EXECUTE FUNCTION lg()",
        "CREATE TRIGGER lbt AFTER INSERT ON s3.d REFERENCING NEW TABLE AS nt \
         FOR EACH STATEMENT EXECUTE FUNCTION ln()",
        "BEGIN",
    ] {
        ok(&mut s, sql);
    }
    let fired = |rows: &str| {
        format!(
            "public.d BEFORE INSERT STATEMENT\npublic.d AFTER INSERT STATEMENT\npublic.d new {rows}\n"
        )
    };
    let counts = "SELECT (SELECT count(*) FROM public.d), (SELECT count(*) FROM s3.d)";
    // in a block the AFTER ones fire as the COPY ends, not at COMMIT
    assert_eq!(copied(&mut s, "COPY d FROM STDIN", "1\n2\n3\n"), "COPY 3");
    assert_eq!(rows(&mut s, "SHOW search_path"), "s3\n");
    assert_eq!(rows(&mut s, "SELECT msg FROM public.lg"), fired("1,2,3"));
    assert_eq!(rows(&mut s, counts), "3|0\n");
    ok(&mut s, "COMMIT");
    assert_eq!(rows(&mut s, "SELECT count(*) FROM public.lg"), "3\n");
    ok(&mut s, "TRUNCATE public.lg");
    assert_eq!(copied(&mut s, "COPY d FROM STDIN", "4\n5\n"), "COPY 2");
    assert_eq!(rows(&mut s, "SHOW search_path"), "\"$user\", public\n");
    assert_eq!(rows(&mut s, "SELECT msg FROM public.lg"), fired("4,5"));
    ok(&mut s, "TRUNCATE public.lg");
    ok(&mut s, "BEGIN");
    let copy = format!("COPY d FROM '{}'", file.display());
    assert_eq!(copied(&mut s, &copy, ""), "COPY 3");
    assert_eq!(rows(&mut s, "SHOW search_path"), "s3\n");
    assert_eq!(rows(&mut s, "SELECT msg FROM public.lg"), fired("1,2,3"));
    assert_eq!(rows(&mut s, counts), "8|0\n");
    ok(&mut s, "COMMIT");
    assert_eq!(rows(&mut s, "SELECT count(*) FROM public.lg"), "3\n");
}

#[test]
fn a_moved_path_checks_the_bound_tables_privilege() {
    let (_child, mut s, _) = bare_server();
    for sql in [
        "CREATE SCHEMA s3",
        "CREATE TABLE public.d (id int)",
        "CREATE TABLE s3.d (id int)",
        "CREATE FUNCTION mv() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN \
         PERFORM set_config('search_path', 's3', true); RETURN NEW; END$$",
        "CREATE TRIGGER mv BEFORE INSERT ON public.d FOR EACH ROW EXECUTE FUNCTION mv()",
        "CREATE ROLE w129r LOGIN",
        "GRANT INSERT, SELECT ON public.d TO w129r",
        "GRANT USAGE ON SCHEMA s3 TO w129r",
        "SET ROLE w129r",
        "BEGIN",
    ] {
        ok(&mut s, sql);
    }
    // the role may not write s3.d, where the path ends up
    assert_eq!(copied(&mut s, "COPY d FROM STDIN", "1\n2\n"), "COPY 2");
    assert_eq!(rows(&mut s, "SHOW search_path"), "s3\n");
    ok(&mut s, "COMMIT");
    ok(&mut s, "RESET ROLE");
    let counts = "SELECT (SELECT count(*) FROM public.d), (SELECT count(*) FROM s3.d)";
    assert_eq!(rows(&mut s, counts), "2|0\n");
    ok(&mut s, "SET ROLE w129r");
    let r = run(&mut s, "INSERT INTO s3.d VALUES (1)", "");
    assert_eq!(
        r.error.as_deref(),
        Some("42501: permission denied for table d")
    );
}

#[test]
fn a_written_schema_checks_that_tables_privilege() {
    let (_child, mut s, _) = bare_server();
    for sql in [
        "CREATE SCHEMA s3",
        "CREATE TABLE public.d (id int)",
        "CREATE TABLE s3.d (id int)",
        "CREATE ROLE w129r LOGIN",
        "GRANT INSERT, SELECT ON s3.d TO w129r",
        "GRANT USAGE ON SCHEMA s3 TO w129r",
        "SET search_path = s3, public",
        "SET ROLE w129r",
        "BEGIN",
    ] {
        ok(&mut s, sql);
    }
    // s3.d, which the bare name reaches, is not the table the COPY names
    let r = run(&mut s, "COPY public.d FROM STDIN", "");
    assert_eq!(
        r.error.as_deref(),
        Some("42501: permission denied for table d")
    );
    ok(&mut s, "ROLLBACK");
    ok(&mut s, "BEGIN");
    assert_eq!(copied(&mut s, "COPY d FROM STDIN", ""), "COPY 0");
    ok(&mut s, "COMMIT");
}
