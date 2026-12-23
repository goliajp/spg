//! What release 9.1.0 committed about a table behind a namesake, or past a
//! deferred key, comes back from its log. The logs are those
//! `goliakk/spg:9.1.0` left when killed after the statements each test names.

use std::net::TcpStream;
use std::path::Path;

use crate::common::ChildGuard;
use crate::e2e_shadowed_update_pairs_920::{session, start};
use crate::e2e_table_locks_920::{connect, ok, q, unique_dir};

/// Release 9.1.0's COMMIT checked nothing it had put off behind a namesake,
/// and the rows it took come back from its log. `shadowed-deferred/910-wal`
/// is what `goliakk/spg:9.1.0` left when killed after:
///
/// ```text
///   CREATE SCHEMA sa
///   CREATE TABLE public.t (id int PRIMARY KEY DEFERRABLE INITIALLY DEFERRED, v int)
///   CREATE TABLE public.u (id int, UNIQUE (id) DEFERRABLE INITIALLY DEFERRED)
///   CREATE TABLE public.m (id int, UNIQUE (id) DEFERRABLE INITIALLY DEFERRED)
///   CREATE TABLE public.p (id int PRIMARY KEY)
///   CREATE TABLE public.c (id int,
///     p int REFERENCES public.p DEFERRABLE INITIALLY DEFERRED)
///   CREATE TABLE sa.t (id int PRIMARY KEY, v int)       and sa.u, sa.m, sa.c
///   INSERT INTO public.t VALUES (1,1),(2,2)
///   INSERT INTO public.u VALUES (1),(2)
///   INSERT INTO public.m VALUES (1)
///   INSERT INTO public.p VALUES (1)
///   SET search_path = sa, public
///   BEGIN; UPDATE public.t SET id = 1 WHERE id = 2;
///     INSERT INTO public.u VALUES (1); COMMIT
///   SET search_path = public
///   BEGIN; INSERT INTO public.m VALUES (1); INSERT INTO public.c VALUES (1, 99);
///     SET LOCAL search_path = sa, public; COMMIT
///   INSERT INTO public.p VALUES (50)
/// ```
#[test]
fn what_an_older_release_committed_unchecked_comes_back() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/shadowed-deferred/910-wal");
    let dir = unique_dir();
    crate::e2e_comments_920::copy_dir(&fixture, &dir);
    let (_guard, addr) = start(&dir, true);
    let mut s = session(&addr);
    for (sql, kept) in [
        ("SELECT id, v FROM public.t ORDER BY v", &["1|1", "1|2"][..]),
        ("SELECT id FROM public.u ORDER BY id", &["1", "1", "2"]),
        ("SELECT id FROM public.m", &["1", "1"]),
        ("SELECT id, p FROM public.c", &["1|99"]),
        ("SELECT id FROM public.p ORDER BY id", &["1", "50"]),
    ] {
        assert_eq!(ok(&mut s, sql), kept, "{sql}");
    }
}

/// The log `goliakk/spg:9.1.0` left in `name`, opened writing `row_redo`.
fn opened(name: &str, row_redo: &str) -> (ChildGuard, String, TcpStream) {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures")
        .join(name)
        .join("910-wal");
    let dir = unique_dir();
    crate::e2e_comments_920::copy_dir(&fixture, &dir);
    let (raw, addrs) = crate::common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .env("SPG_WAL_ROW_REDO", row_redo)
        .with_pgwire()
        .spawn();
    let addr = addrs.pgwire.expect("pgwire listen addr");
    let s = connect(&addr);
    (ChildGuard(raw), addr, s)
}

/// What `reads` answer once the log in `name` is replayed.
fn replayed(name: &str, reads: &[(&str, &[&str])]) {
    for row_redo in ["0", "1"] {
        let (_guard, _, mut s) = opened(name, row_redo);
        for (sql, kept) in reads {
            assert_eq!(ok(&mut s, sql), *kept, "{name}, row redo {row_redo}: {sql}");
        }
    }
}

/// Release 9.1.0 looked a table with rows left for COMMIT up by the name the
/// statement had written, found another table or none, and checked nothing;
/// it altered such a table as well. The logs are of, killed after:
///
/// ```text
/// moved-path
///   CREATE SCHEMA sa
///   CREATE TABLE sa.p (id int PRIMARY KEY)
///   CREATE TABLE sa.c (id int, p int REFERENCES sa.p DEFERRABLE INITIALLY DEFERRED)
///   SET search_path = sa, public
///   BEGIN; INSERT INTO c VALUES (1,99); SET LOCAL search_path = public; COMMIT
///   INSERT INTO sa.p VALUES (50)
/// moved-path-alter: the same tables, then
///   INSERT INTO sa.p VALUES (5)
///   SET search_path = sa, public
///   BEGIN; INSERT INTO c VALUES (2,5); SET LOCAL search_path = public;
///     ALTER TABLE sa.c ADD COLUMN z int; COMMIT
///   INSERT INTO sa.p VALUES (50)
/// moved-path-unique
///   CREATE SCHEMA sa
///   CREATE TABLE sa.t (id int, UNIQUE (id) DEFERRABLE INITIALLY DEFERRED)
///   INSERT INTO sa.t VALUES (1)
///   SET search_path = sa, public
///   BEGIN; INSERT INTO t VALUES (1); SET LOCAL search_path = public; COMMIT
///   INSERT INTO sa.t VALUES (2)
/// deferred-alter
///   CREATE TABLE p (id int PRIMARY KEY)
///   CREATE TABLE c (id int, p int REFERENCES p DEFERRABLE INITIALLY DEFERRED)
///   INSERT INTO p VALUES (1)
///   BEGIN; INSERT INTO c VALUES (1, 1); ALTER TABLE c ADD COLUMN z int; COMMIT
/// ```
#[test]
fn a_deferred_row_whose_name_moved_replays_as_910() {
    replayed(
        "moved-path",
        &[
            ("SELECT id, p FROM sa.c", &["1|99"]),
            ("SELECT id FROM sa.p", &["50"]),
        ],
    );
    replayed(
        "moved-path-alter",
        &[
            ("SELECT id, p, z FROM sa.c", &["2|5|NULL"]),
            ("SELECT id FROM sa.p ORDER BY id", &["5", "50"]),
        ],
    );
    replayed(
        "moved-path-unique",
        &[("SELECT id FROM sa.t ORDER BY id", &["1", "1", "2"])],
    );
    replayed("deferred-alter", &[("SELECT * FROM c", &["1|1|NULL"])]);

    // a new session is held to the key
    let (_guard, addr, _) = opened("moved-path", "1");
    let mut s = session(&addr);
    for sql in [
        "BEGIN",
        "INSERT INTO c VALUES (2, 98)",
        "SET LOCAL search_path = public",
    ] {
        ok(&mut s, sql);
    }
    let refused = q(&mut s, "COMMIT").unwrap_err();
    assert!(refused.starts_with("23503 "), "{refused}");
    ok(&mut s, "BEGIN");
    ok(&mut s, "INSERT INTO c VALUES (3, 50)");
    let refused = q(&mut s, "ALTER TABLE sa.c ADD COLUMN y int").unwrap_err();
    assert!(refused.starts_with("55006 "), "{refused}");
}

/// Release 9.1.0's COMMIT did not look at a table a MERGE wrote, nor at any
/// other table of a statement with a MERGE in a CTE. The logs are of:
///
/// ```text
/// merge-unique
///   CREATE TABLE t (id int, UNIQUE (id) DEFERRABLE INITIALLY DEFERRED)
///   INSERT INTO t VALUES (1)
///   BEGIN; MERGE INTO t USING (SELECT 1 AS id) s ON t.id = -s.id
///     WHEN NOT MATCHED THEN INSERT VALUES (s.id); COMMIT
/// merge-fk
///   CREATE TABLE p (id int PRIMARY KEY)
///   CREATE TABLE c (id int, p int REFERENCES p DEFERRABLE INITIALLY DEFERRED)
///   BEGIN; MERGE INTO c USING (SELECT 1 AS id, 99 AS p) s ON c.id = s.id
///     WHEN NOT MATCHED THEN INSERT VALUES (s.id, s.p); COMMIT
/// cte-merge
///   CREATE TABLE t (id int, UNIQUE (id) DEFERRABLE INITIALLY DEFERRED)
///   CREATE TABLE u (id int, UNIQUE (id) DEFERRABLE INITIALLY DEFERRED)
///   INSERT INTO t VALUES (1)
///   INSERT INTO u VALUES (1)
///   BEGIN; WITH m AS (MERGE INTO t USING (SELECT 1 AS id) s ON t.id = -s.id
///     WHEN NOT MATCHED THEN INSERT VALUES (s.id) RETURNING t.id)
///     INSERT INTO u SELECT id FROM m; COMMIT
/// ```
#[test]
fn what_910_merged_past_a_deferred_key_comes_back() {
    replayed("merge-unique", &[("SELECT id FROM t", &["1", "1"])]);
    replayed(
        "merge-fk",
        &[
            ("SELECT id, p FROM c", &["1|99"]),
            ("SELECT id FROM p", &[]),
        ],
    );
    replayed(
        "cte-merge",
        &[
            ("SELECT id FROM t", &["1", "1"]),
            ("SELECT id FROM u", &["1", "1"]),
        ],
    );

    // a new MERGE is held to the key
    for (name, merge, code) in [
        (
            "merge-unique",
            "MERGE INTO t USING (SELECT 1 AS id) s ON t.id = -s.id \
             WHEN NOT MATCHED THEN INSERT VALUES (s.id)",
            "23505 ",
        ),
        (
            "merge-fk",
            "MERGE INTO c USING (SELECT 2 AS id, 99 AS p) s ON c.id = s.id \
             WHEN NOT MATCHED THEN INSERT VALUES (s.id, s.p)",
            "23503 ",
        ),
    ] {
        let (_guard, _, mut s) = opened(name, "1");
        ok(&mut s, "BEGIN");
        ok(&mut s, merge);
        let refused = q(&mut s, "COMMIT").expect_err(name);
        assert!(refused.starts_with(code), "{name}: {refused}");
    }
}

/// The rows a block took back were not there for its COMMIT to check.
///
/// ```text
/// savepoint-rolled-back
///   CREATE TABLE t (id int, UNIQUE (id) DEFERRABLE INITIALLY DEFERRED)
///   CREATE TABLE u (id int)
///   CREATE TABLE p (id int PRIMARY KEY)
///   CREATE TABLE c (id int, p int REFERENCES p DEFERRABLE INITIALLY DEFERRED)
///   INSERT INTO t VALUES (1)
///   BEGIN; SAVEPOINT s; INSERT INTO t VALUES (1); INSERT INTO c VALUES (1, 99);
///     ROLLBACK TO SAVEPOINT s; INSERT INTO u VALUES (1); COMMIT
/// ```
#[test]
fn a_910_block_rolled_back_to_a_savepoint_replays() {
    replayed(
        "savepoint-rolled-back",
        &[
            ("SELECT id FROM t", &["1"]),
            ("SELECT id FROM u", &["1"]),
            ("SELECT id, p FROM c", &[]),
        ],
    );
}

/// Release 9.1.0's DELETE and COMMIT both took `sa.c` for the child, and the
/// row of `public.c` was left without its parent.
///
/// ```text
///   CREATE SCHEMA sa
///   CREATE TABLE public.p (id int PRIMARY KEY)
///   CREATE TABLE public.c (id int, p int REFERENCES public.p)
///   CREATE TABLE sa.c (id int)
///   INSERT INTO public.p VALUES (5)
/// recheck-orphan
///   BEGIN; INSERT INTO c VALUES (1,5); SET LOCAL search_path = sa, public;
///     DELETE FROM public.p WHERE id = 5; COMMIT
/// recheck-named
///   SET search_path = sa, public
///   BEGIN; INSERT INTO public.c VALUES (1,5); DELETE FROM public.p WHERE id = 5; COMMIT
/// both
///   INSERT INTO public.p VALUES (50)
/// ```
#[test]
fn an_orphan_910_committed_behind_a_namesake_comes_back() {
    for name in ["recheck-orphan", "recheck-named"] {
        replayed(
            name,
            &[
                ("SELECT id, p FROM public.c", &["1|5"]),
                ("SELECT id FROM public.p", &["50"]),
            ],
        );
    }
}

/// A block's COMMIT in the log runs on the path another session set since.
/// Release 9.1.0 had read `sa.t` there, the table the block wrote, and took
/// it; `public.t`, which `t` finds in the replay, holds an older duplicate.
///
/// ```text
/// unwritten-namesake
///   CREATE SCHEMA sa
///   CREATE TABLE public.t (id int, UNIQUE (id) DEFERRABLE INITIALLY DEFERRED)
///   CREATE TABLE sa.t (id int)
///   INSERT INTO public.t VALUES (1)
///   SET search_path = sa, public
///   BEGIN; INSERT INTO public.t VALUES (1); COMMIT
///   BEGIN; INSERT INTO t VALUES (5);
///     another session: SET search_path = public
///     COMMIT
/// ```
#[test]
fn a_910_commit_is_not_held_to_a_table_it_did_not_write() {
    replayed(
        "unwritten-namesake",
        &[
            ("SELECT id FROM public.t", &["1", "1"]),
            ("SELECT id FROM sa.t", &["5"]),
        ],
    );
}
