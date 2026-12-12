//! 9.2.0 — a privilege check reads the relation the statement named, not
//! the bare name along a search path moved since. After
//! `set_config('search_path', 's3', true)` in a transaction block, a role
//! granted only `s3.d` read `public.d` (the check found `s3.d` along the
//! path), and a role granted only `public.d` was refused it. Expected
//! values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

const DENIED: &str = "ERROR:  42501: permission denied for table d";

/// Each statement after a path move, its answer for the role granted
/// `public.d` and for the role granted only `s3.d`.
const CASES: [(&str, &str, &str); 10] = [
    ("SELECT count(*) FROM public.d", "2", DENIED),
    ("SELECT x.id FROM public.d x WHERE x.id = 1", "1", DENIED),
    (
        "SELECT count(*) FROM public.e WHERE id IN (SELECT id FROM public.d)",
        "0",
        DENIED,
    ),
    ("COPY (SELECT id FROM public.d) TO STDOUT", "1\n2", DENIED),
    ("INSERT INTO public.e SELECT id FROM public.d", "", DENIED),
    ("INSERT INTO public.d VALUES (3)", "", DENIED),
    ("UPDATE public.d SET id = id WHERE id = 1", "", DENIED),
    (
        "UPDATE public.e SET id = 0 FROM public.d WHERE public.e.id = public.d.id",
        "",
        DENIED,
    ),
    ("DELETE FROM public.d WHERE id = 1", "", DENIED),
    ("TRUNCATE public.d", "", DENIED),
];

fn engine() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE SCHEMA s3",
        "CREATE TABLE public.d (id int)",
        "INSERT INTO public.d VALUES (1), (2)",
        "CREATE TABLE s3.d (id int)",
        "INSERT INTO s3.d VALUES (10)",
        "CREATE TABLE public.e (id int)",
        "CREATE TABLE public.tt (id int)",
        "CREATE FUNCTION public.mv() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN \
         PERFORM set_config('search_path', 's3', true); RETURN NEW; END$$",
        "CREATE TRIGGER mv BEFORE INSERT ON public.tt FOR EACH ROW EXECUTE FUNCTION public.mv()",
        "CREATE FUNCTION public.rd() RETURNS bigint LANGUAGE plpgsql AS $$BEGIN \
         PERFORM set_config('search_path', 's3', true); RETURN (SELECT count(*) FROM public.d); END$$",
        "CREATE ROLE ra LOGIN",
        "CREATE ROLE rb LOGIN",
        "GRANT USAGE ON SCHEMA s3 TO ra, rb",
        "GRANT SELECT, INSERT, UPDATE, DELETE, TRUNCATE ON public.d TO ra",
        "GRANT SELECT, INSERT, UPDATE, DELETE, TRUNCATE ON s3.d TO rb",
        "GRANT SELECT, INSERT, UPDATE ON public.e TO ra, rb",
        "GRANT INSERT ON public.tt TO ra, rb",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    e
}

/// `sql` run as `role` in a block whose path `mover` moved to `s3`.
fn after_move(e: &mut Engine, role: &str, mover: &str, sql: &str) -> String {
    for s in [&format!("SET ROLE {role}"), "BEGIN", mover] {
        assert!(!run(e, s).starts_with("ERROR"), "{s}");
    }
    assert_eq!(run(e, "SHOW search_path"), "s3", "{mover}");
    let out = run(e, sql);
    for s in ["ROLLBACK", "RESET ROLE"] {
        assert_eq!(run(e, s), "", "{s}");
    }
    out
}

const MOVERS: [&str; 2] = [
    "SELECT set_config('search_path', 's3', true)",
    "INSERT INTO public.tt VALUES (1)",
];

#[test]
fn a_moved_path_grants_no_table_the_role_may_not_read() {
    let mut e = engine();
    for mover in MOVERS {
        for (sql, _, other) in CASES {
            assert_eq!(
                after_move(&mut e, "rb", mover, sql),
                other,
                "{mover}: {sql}"
            );
        }
    }
    // the bare name follows the path, to s3.d
    let bare = "SELECT count(*) FROM d";
    assert_eq!(after_move(&mut e, "rb", MOVERS[0], bare), "1");
}

#[test]
fn a_moved_path_refuses_no_table_the_role_may_read() {
    let mut e = engine();
    for mover in MOVERS {
        for (sql, granted, _) in CASES {
            assert_eq!(
                after_move(&mut e, "ra", mover, sql),
                granted,
                "{mover}: {sql}"
            );
        }
    }
    let bare = "SELECT count(*) FROM d";
    assert_eq!(after_move(&mut e, "ra", MOVERS[0], bare), DENIED);
}

#[test]
fn a_function_that_moves_the_path_reads_the_table_it_names() {
    let mut e = engine();
    for (role, want) in [("ra", "2"), ("rb", DENIED)] {
        for sql in [&format!("SET ROLE {role}"), "BEGIN"] {
            assert_eq!(run(&mut e, sql), "", "{sql}");
        }
        assert_eq!(run(&mut e, "SELECT public.rd()"), want, "{role}");
        for sql in ["ROLLBACK", "RESET ROLE"] {
            assert_eq!(run(&mut e, sql), "", "{sql}");
        }
    }
}

/// A column grant after a path move, as `GRANT SELECT (id) ON public.d`:
/// a read of the ungranted `secret` is refused however the column is named.
const COLUMN_CASES: [(&str, &str); 6] = [
    ("SELECT d.secret FROM public.d", DENIED),
    ("SELECT d.id FROM public.d ORDER BY 1", "1\n2"),
    ("SELECT x.id FROM public.d x ORDER BY 1", "1\n2"),
    ("SELECT x.secret FROM public.d x", DENIED),
    ("SELECT secret FROM public.d", DENIED),
    ("SELECT id FROM public.d ORDER BY 1", "1\n2"),
];

#[test]
fn a_column_grant_holds_for_a_bound_relation_after_a_path_move() {
    let mut e = Engine::new();
    for sql in [
        "CREATE SCHEMA s3",
        "CREATE TABLE public.d (id int, secret text)",
        "INSERT INTO public.d VALUES (1, 'abc'), (2, 'xyz')",
        "CREATE TABLE s3.d (id int, secret text)",
        "INSERT INTO s3.d VALUES (10, 's3')",
        "CREATE ROLE rg LOGIN",
        "GRANT USAGE ON SCHEMA s3 TO rg",
        "GRANT SELECT (id) ON public.d TO rg",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    for (sql, want) in COLUMN_CASES {
        assert_eq!(after_move(&mut e, "rg", MOVERS[0], sql), want, "{sql}");
    }
}
