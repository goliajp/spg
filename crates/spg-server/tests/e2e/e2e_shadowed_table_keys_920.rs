//! 9.2.0 — what a statement leaves for later about `public.t` stays about
//! `public.t` when `sa.t` stands ahead of it on the search path: what a
//! foreign key's action wrote, and what COMMIT still has to check. Answers
//! are PostgreSQL 18.6's.

use std::net::TcpStream;

use crate::common::ChildGuard;
use crate::e2e_shadowed_update_pairs_920::{session, start};
use crate::e2e_table_locks_920::{connect, ok, q, unique_dir};

/// A server, with a log or without one, and a session that ran `setup`
/// before `sa` came ahead of `public` on its path.
fn server(logged: bool, setup: &[&str]) -> (ChildGuard, String, TcpStream) {
    let (guard, addr) = start(&unique_dir(), logged);
    let mut s = connect(&addr);
    for sql in setup {
        ok(&mut s, sql);
    }
    ok(&mut s, "SET search_path = sa, public");
    (guard, addr, s)
}

const CASCADES: [&str; 7] = [
    "CREATE SCHEMA sa",
    "CREATE TABLE public.p (id int PRIMARY KEY)",
    "CREATE TABLE public.c (id int, \
     p int REFERENCES public.p ON UPDATE CASCADE ON DELETE CASCADE)",
    "CREATE TABLE sa.c (id int, p int)",
    "INSERT INTO public.p VALUES (1), (5)",
    "INSERT INTO public.c VALUES (1, 1), (5, 5)",
    "INSERT INTO sa.c VALUES (7, 70)",
];

#[test]
fn a_refresh_reads_what_a_cascade_wrote() {
    for (logged, block) in [(true, false), (true, true), (false, false), (false, true)] {
        let (_guard, _, mut s) = server(logged, &CASCADES);
        let at = format!("log {logged}, block {block}");
        for sql in [
            "CREATE MATERIALIZED VIEW public.total AS SELECT sum(p) FROM public.c",
            "CREATE MATERIALIZED VIEW public.kept AS SELECT id, p FROM public.c",
            "REFRESH MATERIALIZED VIEW public.total",
            "REFRESH MATERIALIZED VIEW public.kept",
        ] {
            ok(&mut s, sql);
        }
        for (sql, total, kept) in [
            (
                "UPDATE public.p SET id = 2 WHERE id = 1",
                "7",
                &["1|2", "5|5"][..],
            ),
            ("DELETE FROM public.p WHERE id = 5", "2", &["1|2"]),
        ] {
            if block {
                ok(&mut s, "BEGIN");
            }
            ok(&mut s, sql);
            if block {
                ok(&mut s, "COMMIT");
            }
            ok(&mut s, "REFRESH MATERIALIZED VIEW public.total");
            ok(&mut s, "REFRESH MATERIALIZED VIEW public.kept");
            let read = ok(&mut s, "SELECT * FROM public.total");
            assert_eq!(read, [total], "{sql}: {at}");
            let read = ok(&mut s, "SELECT * FROM public.kept ORDER BY id");
            assert_eq!(read, kept, "{sql}: {at}");
        }
        let counts = "SELECT schemaname, n_tup_ins, n_tup_upd, n_tup_del \
                      FROM pg_stat_user_tables WHERE relname = 'c' ORDER BY 1";
        assert_eq!(ok(&mut s, counts), ["public|2|1|1", "sa|1|0|0"], "{at}");
    }
}

#[test]
fn a_childs_trigger_reads_the_table_ahead_of_it() {
    let (_guard, _, mut s) = server(true, &CASCADES);
    for sql in [
        "CREATE FUNCTION public.f() RETURNS trigger LANGUAGE plpgsql AS \
         'BEGIN NEW.id := (SELECT max(p) FROM sa.c); RETURN NEW; END'",
        "CREATE TRIGGER t BEFORE UPDATE ON public.c \
         FOR EACH ROW EXECUTE FUNCTION public.f()",
        "UPDATE public.p SET id = 2 WHERE id = 1",
    ] {
        ok(&mut s, sql);
    }
    let read = ok(&mut s, "SELECT id, p FROM public.c ORDER BY p");
    assert_eq!(read, ["70|2", "5|5"]);
}

/// Without a log the block does not lock the parent it found, and COMMIT
/// looks for it again: the row's own `id` is not that parent.
#[test]
fn a_child_of_its_namesake_is_not_its_own_parent() {
    for level in ["READ COMMITTED", "REPEATABLE READ"] {
        let (_guard, addr, mut s) = server(
            false,
            &[
                "CREATE SCHEMA sa",
                "CREATE TABLE sa.c (id int PRIMARY KEY)",
                "CREATE TABLE public.c (id int, p int REFERENCES sa.c (id))",
                "INSERT INTO sa.c VALUES (3)",
            ],
        );
        let mut a = session(&addr);
        ok(&mut a, &format!("BEGIN ISOLATION LEVEL {level}"));
        ok(&mut a, "INSERT INTO public.c VALUES (3, 3)");
        ok(&mut s, "BEGIN");
        ok(&mut s, "DELETE FROM sa.c WHERE id = 3");
        ok(&mut s, "COMMIT");
        let refused = q(&mut a, "COMMIT").unwrap_err();
        assert!(refused.starts_with("40001 "), "{level}: {refused}");
        let left = ok(&mut s, "SELECT id FROM public.c");
        assert_eq!(left, [""; 0], "{level}");
    }
}

/// The parent goes, and a child another session committed since the
/// block's snapshot stays without it.
#[test]
fn a_parent_is_not_taken_from_a_child_of_its_namesake() {
    let (_guard, addr, mut s) = server(
        false,
        &[
            "CREATE SCHEMA sa",
            "CREATE TABLE sa.c (id int PRIMARY KEY)",
            "CREATE TABLE public.c (id int, p int REFERENCES sa.c (id))",
            "INSERT INTO sa.c VALUES (3)",
        ],
    );
    let mut a = session(&addr);
    ok(&mut a, "BEGIN ISOLATION LEVEL REPEATABLE READ");
    assert_eq!(ok(&mut a, "SELECT id FROM sa.c"), ["3"]);
    ok(&mut s, "INSERT INTO public.c VALUES (3, 3)");
    let refused = q(&mut a, "DELETE FROM sa.c WHERE id = 3")
        .and_then(|_| q(&mut a, "COMMIT"))
        .unwrap_err();
    assert!(
        refused.starts_with("40001 ") || refused.starts_with("23503 "),
        "{refused}"
    );
    let _ = q(&mut a, "ROLLBACK");
    assert_eq!(ok(&mut s, "SELECT id FROM sa.c"), ["3"]);
}

/// A deferred key is checked in the table it was left for, whatever the
/// path says at COMMIT or at `SET CONSTRAINTS`.
#[test]
fn a_deferred_key_is_checked_in_its_own_table() {
    for logged in [true, false] {
        for (key, code) in [
            ("PRIMARY KEY (id) DEFERRABLE INITIALLY DEFERRED", "23505 "),
            ("UNIQUE (id) DEFERRABLE INITIALLY DEFERRED", "23505 "),
            (
                "EXCLUDE USING gist (r WITH &&) DEFERRABLE INITIALLY DEFERRED",
                "23P01 ",
            ),
        ] {
            let table = format!("CREATE TABLE public.t (id int, r int4range, {key})");
            let (_guard, _, mut s) = server(
                logged,
                &[
                    "CREATE SCHEMA sa",
                    &table,
                    "CREATE TABLE sa.t (id int PRIMARY KEY, r int4range)",
                    "INSERT INTO public.t VALUES (1, '[1,3)'), (2, '[5,7)')",
                ],
            );
            let insert = "INSERT INTO public.t VALUES (1, '[1,3)')";
            for steps in [
                &[
                    "BEGIN",
                    "UPDATE public.t SET id = 1, r = '[1,3)' WHERE id = 2",
                    "COMMIT",
                ][..],
                &["BEGIN", insert, "SET CONSTRAINTS ALL IMMEDIATE"],
                &[
                    "SET search_path = public",
                    "BEGIN",
                    insert,
                    "SET LOCAL search_path = sa, public",
                    "COMMIT",
                ],
            ] {
                let (last, before) = steps.split_last().unwrap();
                for sql in before {
                    ok(&mut s, sql);
                }
                let at = format!("{key}, log {logged}: {steps:?}");
                let refused = q(&mut s, last).expect_err(&at);
                assert!(refused.starts_with(code), "{at}: {refused}");
                let _ = q(&mut s, "ROLLBACK");
                let left = ok(&mut s, "SELECT * FROM public.t ORDER BY id");
                assert_eq!(left, ["1|[1,3)", "2|[5,7)"], "{at}");
            }
        }
    }
}

#[test]
fn a_deferred_foreign_key_is_checked_in_its_own_table() {
    for logged in [true, false] {
        let (_guard, _, mut s) = server(
            logged,
            &[
                "CREATE SCHEMA sa",
                "CREATE TABLE sa.c (id int PRIMARY KEY, p int)",
                "CREATE TABLE public.c (id int, \
                 p int REFERENCES sa.c DEFERRABLE INITIALLY DEFERRED)",
            ],
        );
        for path in ["public", "sa, public"] {
            ok(&mut s, &format!("SET search_path = {path}"));
            ok(&mut s, "BEGIN");
            // its own `id` is not the parent it names
            ok(&mut s, "INSERT INTO public.c VALUES (9, 9)");
            ok(&mut s, "SET LOCAL search_path = sa, public");
            let refused = q(&mut s, "COMMIT").expect_err(path);
            assert!(refused.starts_with("23503 "), "{path}: {refused}");
            assert_eq!(ok(&mut s, "SELECT id FROM public.c"), [""; 0]);
        }
        ok(&mut s, "BEGIN");
        ok(&mut s, "INSERT INTO public.c VALUES (9, 9)");
        let refused = q(&mut s, "ALTER TABLE public.c ADD COLUMN z int").unwrap_err();
        assert!(refused.starts_with("55006 "), "{refused}");
        ok(&mut s, "ROLLBACK");
    }
}
