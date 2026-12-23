//! 9.2.0 — an update of `public.t` is followed as one of `public.t` when
//! `sa.t` stands ahead of it on the search path: a statement waiting for the
//! row goes on from its new version. Answers are PostgreSQL 18.6's.

use std::net::TcpStream;
use std::path::Path;
use std::time::Duration;

use crate::common;
use crate::e2e_mysql_nonstrict_update_null_920::crash;
use crate::e2e_table_locks_920::{connect, ok, q, unique_dir};

/// A server on `dir`; without a log, a block works on a copy of the database
/// and COMMIT writes its rows again onto what others committed.
pub(crate) fn start(dir: &Path, logged: bool) -> (common::ChildGuard, String) {
    let server = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-");
    let server = if logged {
        server.arg_path(&dir.join("d.wal"))
    } else {
        server.arg("-")
    };
    let (raw, addrs) = server.with_pgwire().spawn();
    (
        common::ChildGuard(raw),
        addrs.pgwire.expect("pgwire listen addr"),
    )
}

pub(crate) fn session(addr: &str) -> TcpStream {
    let mut s = connect(addr);
    ok(&mut s, "SET search_path = sa, public");
    s
}

/// `first` in a block of `level`, `second` waiting for its row, `beside`
/// committed meanwhile; then what `read` answers.
fn waited(addr: &str, level: &str, [first, beside, second, read]: [&str; 4]) -> Vec<String> {
    let (mut a, mut b) = (session(addr), session(addr));
    ok(&mut a, &format!("BEGIN ISOLATION LEVEL {level}"));
    ok(&mut a, first);
    let sql = String::from(second);
    let waits = std::thread::spawn(move || ok(&mut b, &sql));
    std::thread::sleep(Duration::from_millis(300));
    assert!(!waits.is_finished(), "{first}: {second} did not wait");
    ok(&mut session(addr), beside);
    ok(&mut a, "COMMIT");
    waits.join().unwrap();
    ok(&mut a, read)
}

const SETUP: [&str; 12] = [
    "CREATE SCHEMA sa",
    "CREATE TABLE public.t (id int PRIMARY KEY, v int)",
    "CREATE TABLE sa.t (id int PRIMARY KEY, v int)",
    "CREATE VIEW public.w AS SELECT id, v FROM public.t",
    "CREATE TABLE public.p (id int PRIMARY KEY)",
    "CREATE TABLE public.c (id int PRIMARY KEY, \
     p int REFERENCES public.p ON UPDATE CASCADE, v int)",
    "CREATE TABLE sa.c (id int PRIMARY KEY, p int, v int)",
    "INSERT INTO public.t VALUES (1, 0), (2, 0), (3, 0), (4, 0), (5, 0)",
    "INSERT INTO sa.t VALUES (1, 700), (2, 700), (3, 700), (4, 700), (5, 700)",
    "INSERT INTO public.p VALUES (1)",
    "INSERT INTO public.c VALUES (1, 1, 0)",
    "INSERT INTO sa.c VALUES (1, 1, 700)",
];

#[test]
fn a_waiting_update_follows_a_row_of_a_shadowed_table() {
    for (logged, level) in [
        (false, "READ COMMITTED"),
        (false, "REPEATABLE READ"),
        (true, "READ COMMITTED"),
        (true, "REPEATABLE READ"),
    ] {
        let dir = unique_dir();
        let (_guard, addr) = start(&dir, logged);
        let mut s = connect(&addr);
        for sql in SETUP {
            ok(&mut s, sql);
        }
        for (id, first) in [
            (1, "UPDATE public.t SET v = v + 1 WHERE id = 1"),
            (
                2,
                "INSERT INTO public.t VALUES (2, 9) ON CONFLICT (id) DO UPDATE SET v = t.v + 1",
            ),
            (
                3,
                "MERGE INTO public.t USING (VALUES (3)) AS n (id) ON t.id = n.id \
                 WHEN MATCHED THEN UPDATE SET v = t.v + 1",
            ),
            (4, "UPDATE public.w SET v = v + 1 WHERE id = 4"),
            (5, "UPDATE public.t SET v = v + 1 WHERE v = 0 AND id = 5"),
        ] {
            // without a log these two hold no row lock to wait for
            if !logged && (id == 2 || id == 3) {
                continue;
            }
            let left = waited(
                &addr,
                level,
                [
                    first,
                    &format!("INSERT INTO public.t VALUES ({}, 0)", id + 100),
                    &format!("UPDATE public.t SET v = v + 10 WHERE id = {id}"),
                    &format!("SELECT id, v FROM public.t WHERE id = {id}"),
                ],
            );
            assert_eq!(left, [format!("{id}|11")], "{first}: log {logged}, {level}");
        }
        let left = waited(
            &addr,
            level,
            [
                "UPDATE public.p SET id = 2",
                "INSERT INTO public.c VALUES (9, NULL, 0)",
                "UPDATE public.c SET v = v + 10 WHERE id = 1",
                "SELECT id, p, v FROM public.c WHERE id = 1",
            ],
        );
        assert_eq!(left, ["1|2|10"], "log {logged}, {level}");
        assert_eq!(
            ok(&mut s, "SELECT sum(v), count(*) FROM sa.t"),
            ["3500|5"],
            "log {logged}, {level}"
        );
        assert_eq!(ok(&mut s, "SELECT id, p, v FROM sa.c"), ["1|1|700"]);
    }
}

/// A cursor of the block follows a row its own statement moved.
#[test]
fn a_cursor_follows_its_row_of_a_shadowed_table() {
    for logged in [true, false] {
        let dir = unique_dir();
        let (_guard, addr) = start(&dir, logged);
        let mut s = connect(&addr);
        for sql in SETUP {
            ok(&mut s, sql);
        }
        let mut a = session(&addr);
        for (id, moved) in [
            (1, "UPDATE public.t SET v = v + 1 WHERE id = 1"),
            (
                2,
                "INSERT INTO public.t VALUES (2, 9) ON CONFLICT (id) DO UPDATE SET v = t.v + 1",
            ),
            (
                3,
                "MERGE INTO public.t USING (VALUES (3)) AS n (id) ON t.id = n.id \
                 WHEN MATCHED THEN UPDATE SET v = t.v + 1",
            ),
        ] {
            ok(&mut a, "BEGIN");
            ok(
                &mut a,
                &format!("DECLARE c CURSOR FOR SELECT id FROM public.t WHERE id = {id} FOR UPDATE"),
            );
            assert_eq!(ok(&mut a, "FETCH c"), [id.to_string()]);
            ok(&mut a, moved);
            ok(&mut a, "UPDATE public.t SET v = v + 10 WHERE CURRENT OF c");
            ok(&mut a, "COMMIT");
            assert_eq!(
                ok(&mut s, &format!("SELECT v FROM public.t WHERE id = {id}")),
                ["11"],
                "{moved}: log {logged}"
            );
        }
        assert_eq!(ok(&mut s, "SELECT sum(v) FROM sa.t"), ["3500"]);
    }
}

/// `mysql-prefixed-unique/910-wal`, whose table `q` holds `bar` and `BAR`
/// under a key 9.1.0 compared by bytes.
#[test]
fn a_kept_duplicate_of_a_shadowed_table_can_be_updated() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/mysql-prefixed-unique/910-wal");
    for level in ["READ COMMITTED", "REPEATABLE READ"] {
        let dir = unique_dir();
        crate::e2e_comments_920::copy_dir(&fixture, &dir);
        // the start replays the log and leaves its rows in the data file
        let (guard, _) = start(&dir, true);
        crash(guard);
        let (_guard, addr) = start(&dir, false);
        let mut s = connect(&addr);
        ok(&mut s, "CREATE SCHEMA sa");
        ok(&mut s, "CREATE TABLE sa.q (id int PRIMARY KEY, s text)");
        let left = waited(
            &addr,
            level,
            [
                "UPDATE public.q SET id = 21 WHERE id = 1",
                "INSERT INTO public.q VALUES (50, 'other')",
                "UPDATE public.q SET id = id + 100 WHERE s = 'BAR' AND id <> 30",
                "SELECT id, s FROM public.q ORDER BY id",
            ],
        );
        assert_eq!(
            left,
            ["2|FOOY", "4|Foo", "8|BaRe", "30|bar", "50|other", "121|BAR"],
            "{level}"
        );
        let mut a = session(&addr);
        for (id, first) in [
            (
                122,
                "INSERT INTO public.q VALUES (121, 'new') ON CONFLICT (id) DO UPDATE SET id = 122",
            ),
            (
                123,
                "MERGE INTO public.q USING (VALUES (122)) AS n (id) ON q.id = n.id \
                 WHEN MATCHED THEN UPDATE SET id = 123",
            ),
        ] {
            ok(&mut a, &format!("BEGIN ISOLATION LEVEL {level}"));
            ok(&mut a, first);
            ok(
                &mut s,
                &format!("INSERT INTO public.q VALUES ({id}0, '{}th')", id % 10),
            );
            ok(&mut a, "COMMIT");
            let moved = format!("SELECT s FROM public.q WHERE id = {id}");
            assert_eq!(ok(&mut s, &moved), ["BAR"], "{first}: {level}");
        }
    }
}

/// The foreign keys' children, public's and then sa's.
const CHILDREN: &str = "SELECT 'c', id, p FROM public.c UNION ALL SELECT 'n', id, p FROM public.n \
     UNION ALL SELECT 'sa.c', id, p FROM sa.c UNION ALL SELECT 'sa.n', id, p FROM sa.n \
     ORDER BY 1, 2";
const SHADOWS: [&str; 6] = [
    "sa.c|1|1", "sa.c|5|5", "sa.c|6|6", "sa.n|1|1", "sa.n|5|5", "sa.n|6|6",
];

/// Release 9.1.0's action changed no child behind a namesake, and what it
/// left comes back from its log. `shadowed-cascade/910-wal` is what
/// `goliakk/spg:9.1.0`, run with `SPG_WAL_ROW_REDO=0`, left when killed
/// after:
///
/// ```text
///   CREATE SCHEMA sa
///   CREATE TABLE public.p (id int PRIMARY KEY)
///   CREATE TABLE public.c (id int PRIMARY KEY,
///     p int REFERENCES public.p ON UPDATE CASCADE ON DELETE CASCADE)
///   CREATE TABLE public.n (id int PRIMARY KEY,
///     p int REFERENCES public.p ON UPDATE SET NULL ON DELETE SET NULL)
///   CREATE TABLE sa.c (id int PRIMARY KEY, p int)
///   CREATE TABLE sa.n (id int PRIMARY KEY, p int)
///   CREATE TABLE public.r (id int PRIMARY KEY, p int REFERENCES public.p)
///   CREATE TABLE sa.r (id int PRIMARY KEY, p int)
///   INSERT INTO public.p VALUES (1),(5),(6),(7)
///   INSERT INTO public.c VALUES (1,1),(5,5),(6,6)       and public.n, sa.c, sa.n
///   INSERT INTO public.r VALUES (7,7)
///   UPDATE public.p SET id = 60 WHERE id = 6
///   SET search_path = sa, public
///   UPDATE public.p SET id = 2 WHERE id = 1
///   DELETE FROM public.p WHERE id = 5
///   DELETE FROM p WHERE id = 60
///   DELETE FROM public.p WHERE id = 7
/// ```
#[test]
fn a_foreign_keys_action_writes_its_own_child() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/shadowed-cascade/910-wal");
    for logged in [true, false] {
        let dir = unique_dir();
        crate::e2e_comments_920::copy_dir(&fixture, &dir);
        let (guard, _) = start(&dir, true);
        crash(guard);
        let (_guard, addr) = start(&dir, logged);
        let mut s = session(&addr);
        let kept = ["c|1|1", "c|5|5", "c|6|60", "n|1|1", "n|5|5", "n|6|NULL"];
        assert_eq!(ok(&mut s, CHILDREN), [&kept[..], &SHADOWS].concat());
        // it deleted the parent of a row that does not let it go, too
        assert_eq!(ok(&mut s, "SELECT id FROM public.p"), ["2"]);
        assert_eq!(ok(&mut s, "SELECT id, p FROM public.r"), ["7|7"]);

        // the same statements now, as PostgreSQL 18.6 answers them
        for sql in [
            "TRUNCATE public.c, public.n, public.r, public.p",
            "INSERT INTO public.p VALUES (1), (5), (7)",
            "INSERT INTO public.c VALUES (1, 1), (5, 5)",
            "INSERT INTO public.n VALUES (1, 1), (5, 5)",
            "UPDATE public.p SET id = 2 WHERE id = 1",
            "DELETE FROM public.p WHERE id = 5",
        ] {
            ok(&mut s, sql);
        }
        let now = ["c|1|2", "n|1|NULL", "n|5|NULL"];
        assert_eq!(ok(&mut s, CHILDREN), [&now[..], &SHADOWS].concat());

        // on to the children's children, through public's triggers
        for sql in [
            "ALTER TABLE public.c ADD UNIQUE (p)",
            "CREATE TABLE public.g (id int PRIMARY KEY, \
             p int REFERENCES public.c (p) ON UPDATE CASCADE ON DELETE CASCADE)",
            "CREATE TABLE sa.g (id int PRIMARY KEY, p int)",
            "INSERT INTO public.c VALUES (7, 7)",
            "INSERT INTO public.g VALUES (1, 2), (7, 7)",
            "INSERT INTO sa.g VALUES (1, 2), (7, 7)",
            "CREATE FUNCTION public.moved() RETURNS trigger LANGUAGE plpgsql \
             AS 'BEGIN NEW.id := NEW.id + 100; RETURN NEW; END'",
            "CREATE TRIGGER moved BEFORE UPDATE ON public.c \
             FOR EACH ROW EXECUTE FUNCTION public.moved()",
            "UPDATE public.p SET id = 3 WHERE id = 2",
            "DELETE FROM public.p WHERE id = 7",
        ] {
            ok(&mut s, sql);
        }
        assert_eq!(ok(&mut s, "SELECT id, p FROM public.c"), ["101|3"]);
        assert_eq!(ok(&mut s, "SELECT id, p FROM public.g"), ["1|3"]);
        assert_eq!(
            ok(&mut s, "SELECT id, p FROM sa.g ORDER BY id"),
            ["1|2", "7|7"]
        );
        assert_eq!(ok(&mut s, CHILDREN)[3..], SHADOWS);
    }
}

/// A block without a log commits what it wrote to a shadowed table by the
/// table's own key: the parent of its row is looked for again, and a row a
/// WITH query wrote stays when a trigger's statement joins it.
#[test]
fn a_block_on_a_copy_commits_its_own_table() {
    let dir = unique_dir();
    let (_guard, addr) = start(&dir, false);
    let mut s = connect(&addr);
    for sql in SETUP {
        ok(&mut s, sql);
    }
    let mut a = session(&addr);
    ok(&mut s, "INSERT INTO public.p VALUES (3)");
    ok(&mut a, "BEGIN");
    ok(&mut a, "INSERT INTO public.c VALUES (3, 3, 0)");
    // alone it would wait for the row; a block on a copy finds none
    ok(&mut s, "BEGIN");
    ok(&mut s, "DELETE FROM public.p WHERE id = 3");
    ok(&mut s, "COMMIT");
    let refused = q(&mut a, "COMMIT").unwrap_err();
    assert!(refused.starts_with("40001 "), "{refused}");
    assert_eq!(ok(&mut s, "SELECT id FROM public.c"), ["1"]);

    for sql in [
        "CREATE TABLE public.l (id int PRIMARY KEY)",
        "CREATE FUNCTION public.logged() RETURNS trigger LANGUAGE plpgsql \
         AS 'BEGIN INSERT INTO public.t VALUES (NEW.id + 100, 1); RETURN NEW; END'",
        "CREATE TRIGGER logged AFTER INSERT ON public.l \
         FOR EACH ROW EXECUTE FUNCTION public.logged()",
    ] {
        ok(&mut s, sql);
    }
    ok(&mut a, "BEGIN");
    ok(
        &mut a,
        "WITH x AS (INSERT INTO public.t VALUES (55, 5) RETURNING id) \
         INSERT INTO public.l SELECT id FROM x",
    );
    ok(&mut a, "COMMIT");
    assert_eq!(
        ok(
            &mut s,
            "SELECT id, v FROM public.t WHERE id > 5 ORDER BY id"
        ),
        ["55|5", "155|1"]
    );
}
