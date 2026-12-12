//! 9.2.0 — an UPDATE or DELETE that reads a column of its target through
//! the target's alias needs SELECT on that column. The gate read the WHERE
//! and RETURNING against the bare target with no alias, so `x.secret` in
//! `UPDATE d AS x … WHERE x.secret = 'abc'` was never counted as read and a
//! role without SELECT learned `secret` from the row count. The same held
//! for `d.secret` once the path had moved past `public.d`, where the target
//! is read under its written name. Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

const DENIED: &str = "ERROR:  42501: permission denied for table d";

/// Each statement, its answer for the role with no SELECT on `d` and for
/// the role granted `SELECT (id)`; both may UPDATE and DELETE it.
const CASES: [(&str, &str, &str); 8] = [
    ("UPDATE d AS x SET id = 0", "", ""),
    (
        "UPDATE d AS x SET id = 0 WHERE x.secret = 'abc'",
        DENIED,
        DENIED,
    ),
    (
        "UPDATE d x SET id = 0 WHERE x.id = 1 RETURNING x.id",
        DENIED,
        "0",
    ),
    (
        "UPDATE d x SET id = 5 WHERE x.id = 2 RETURNING x.secret",
        DENIED,
        DENIED,
    ),
    ("DELETE FROM d AS x", "", ""),
    ("DELETE FROM d AS x WHERE x.secret = 'abc'", DENIED, DENIED),
    ("DELETE FROM d x WHERE x.id = 1 RETURNING x.id", DENIED, "1"),
    ("DELETE FROM d x RETURNING x.secret", DENIED, DENIED),
];

/// The same after `set_config('search_path', 's3', true)` in the block,
/// with `s3.d` now first along the path.
const MOVED: [(&str, &str, &str); 6] = [
    (
        "UPDATE public.d SET id = 0 WHERE d.secret = 'abc'",
        DENIED,
        DENIED,
    ),
    (
        "UPDATE public.d SET id = 0 WHERE d.id = 1 RETURNING d.id",
        DENIED,
        "0",
    ),
    (
        "DELETE FROM public.d WHERE d.secret = 'abc'",
        DENIED,
        DENIED,
    ),
    (
        "DELETE FROM public.d WHERE d.id = 1 RETURNING d.id",
        DENIED,
        "1",
    ),
    (
        "UPDATE public.d AS x SET id = 0 WHERE x.secret = 'abc'",
        DENIED,
        DENIED,
    ),
    (
        "UPDATE public.d AS x SET id = 0 WHERE x.id = 1 RETURNING x.id",
        DENIED,
        "0",
    ),
];

fn engine() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE SCHEMA s3",
        "CREATE TABLE public.d (id int, secret text)",
        "INSERT INTO public.d VALUES (1, 'abc'), (2, 'xyz')",
        "CREATE TABLE s3.d (id int, secret text)",
        "INSERT INTO s3.d VALUES (10, 'abc')",
        "CREATE ROLE rn LOGIN",
        "CREATE ROLE rc LOGIN",
        "GRANT USAGE ON SCHEMA s3 TO rn, rc",
        "GRANT UPDATE, DELETE ON public.d TO rn, rc",
        "GRANT SELECT (id) ON public.d TO rc",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    e
}

/// `sql` run as `role` in a block, after `prelude`.
fn in_block(e: &mut Engine, role: &str, prelude: Option<&str>, sql: &str) -> String {
    for s in [&format!("SET ROLE {role}"), "BEGIN"] {
        assert_eq!(run(e, s), "", "{s}");
    }
    if let Some(p) = prelude {
        assert_eq!(run(e, p), "s3", "{p}");
    }
    let out = run(e, sql);
    for s in ["ROLLBACK", "RESET ROLE"] {
        assert_eq!(run(e, s), "", "{s}");
    }
    out
}

const MOVER: &str = "SELECT set_config('search_path', 's3', true)";

#[test]
fn a_write_reads_its_target_through_the_alias() {
    let mut e = engine();
    for (sql, none, id_only) in CASES {
        assert_eq!(in_block(&mut e, "rn", None, sql), none, "rn: {sql}");
        assert_eq!(in_block(&mut e, "rc", None, sql), id_only, "rc: {sql}");
    }
}

#[test]
fn a_write_reads_its_target_by_name_after_a_path_move() {
    let mut e = engine();
    for (sql, none, id_only) in MOVED {
        let mv = Some(MOVER);
        assert_eq!(in_block(&mut e, "rn", mv, sql), none, "rn: {sql}");
        assert_eq!(in_block(&mut e, "rc", mv, sql), id_only, "rc: {sql}");
    }
}
