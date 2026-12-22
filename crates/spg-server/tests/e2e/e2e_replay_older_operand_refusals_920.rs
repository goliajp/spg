//! A log the published 9.1.0 server wrote holds statements this release
//! refuses before it reads a row, for the types of their operands, the
//! names they call or the type a value has for its column. 9.1.0 judged
//! those where a row reached them, so the statements committed; they replay
//! to what it answered, and the same text from a client is still refused.
//!
//! The fixture is the log goliakk/spg:9.1.0 left when killed after these
//! statements, before any checkpoint; the values below are what it answered
//! just before:
//!
//! ```text
//!   CREATE TABLE z (a int, b int, t text, d date, k int)
//!   INSERT INTO z VALUES (0, 2, 'x', '2020-01-01', 1), (0, 4, 'y', '2020-01-02', 2)
//!   CREATE TABLE e (a int, b int, t text)
//!   CREATE TABLE u (id int PRIMARY KEY, n int)
//!   INSERT INTO u VALUES (1, 1)
//!   CREATE TABLE m (id int, n int)
//!   INSERT INTO m VALUES (1, 0), (2, 0)
//!   CREATE TABLE h (n int, how text)
//!   CREATE FUNCTION p1(int) RETURNS int LANGUAGE sql AS 'SELECT 1'
//!   CREATE FUNCTION fb() RETURNS bigint LANGUAGE sql AS 'SELECT count(*) FROM z WHERE k > 0
//!       OR length(b) = 1'
//!   UPDATE z SET a = a + 1 WHERE k > 0 OR length(b) = 1
//!   UPDATE z SET a = a + 2 WHERE k > 0 OR b = t
//!   UPDATE z SET a = a + 4 WHERE k > 0 OR t - 1 = 2
//!   UPDATE z SET a = a + 8 WHERE k > 0 OR b || a = 3
//!   UPDATE z SET a = a + 16 WHERE k > 0 OR (b COLLATE "C") = t
//!   UPDATE z SET a = a + 32 WHERE k > 0 OR b IN ('q')
//!   UPDATE z SET a = a + 64 WHERE k > 0 OR b IN (SELECT t FROM e)
//!   UPDATE z SET a = a + 128 WHERE k > 0 OR -t = 1
//!   UPDATE z SET a = a + 256 WHERE k > 0 OR p1(t) = 1
//!   UPDATE z SET a = a + 512 WHERE k > 0 OR nosuchfn(b) = 1
//!   UPDATE z SET a = a + 1024 WHERE k > 0 OR sum(b) = 1
//!   UPDATE z SET a = a + 2048 WHERE k > 0 OR t COLLATE nosuch = 'x'
//!   DELETE FROM z WHERE k = 2 AND (k = 2 OR length(b) = 1)
//!   DELETE FROM e WHERE b
//!   INSERT INTO z (a, k) SELECT CASE WHEN true THEN 1 ELSE length(b) END, 3 FROM z WHERE k =
//!       1
//!   INSERT INTO z (a, k) SELECT count(length(b)), 4 FROM e
//!   INSERT INTO z (a, k) VALUES (CASE WHEN true THEN 1 ELSE length(1) END, 5)
//!   INSERT INTO z (a, k) SELECT '9'::text, 6
//!   INSERT INTO z (a, k) SELECT count(public.length(b)), 7 FROM e
//!   UPDATE z SET a = a + 1 WHERE k = 5 RETURNING CASE WHEN true THEN 1 ELSE length(a) END
//!   WITH q AS (SELECT 1 AS x FROM e WHERE length(b) = 1) UPDATE z SET a = a + 1 WHERE k = 6
//!       AND NOT EXISTS (SELECT 1 FROM q)
//!   WITH q AS (SELECT length(b) AS l FROM e) INSERT INTO z (a, k) SELECT count(l), 8 FROM q
//!   INSERT INTO z (a, k) SELECT fb(), 9
//!   INSERT INTO u VALUES (1, 5) ON CONFLICT (id) DO UPDATE SET n = u.n + excluded.n WHERE
//!       u.id = 1 OR length(u.n) = 1
//!   INSERT INTO u VALUES (1, 5) ON CONFLICT (id) DO UPDATE SET n = n + 10
//!   MERGE INTO m USING z ON m.id = z.k AND (m.id = z.k OR length(z.b) = 1) WHEN MATCHED THEN
//!       UPDATE SET n = CASE WHEN true THEN 7 ELSE length(z.b) END
//!   MERGE INTO m USING e ON m.id = length(e.b) WHEN NOT MATCHED BY SOURCE AND m.id = 2 THEN
//!       DELETE
//!   CREATE TABLE ct AS SELECT a, CASE WHEN true THEN 1 ELSE length(b) END AS l FROM z WHERE
//!       k > 0 OR length(b) = 1
//!   DO $$ BEGIN DELETE FROM e WHERE length(b) = 1; INSERT INTO h VALUES (1, 'ran');
//!       EXCEPTION WHEN others THEN INSERT INTO h VALUES (1, 'refused'); END $$
//!   DO $$ BEGIN DELETE FROM e WHERE nosuchfn(b) = 1; INSERT INTO h VALUES (2, 'ran');
//!       EXCEPTION WHEN others THEN INSERT INTO h VALUES (2, 'refused'); END $$
//!   DO $$ BEGIN INSERT INTO e (a) SELECT nosuchfn(b) FROM e; INSERT INTO h VALUES (3,
//!       'ran'); EXCEPTION WHEN others THEN INSERT INTO h VALUES (3, 'refused'); END $$
//!   DO $$ BEGIN INSERT INTO e (a) SELECT a FROM e WHERE sum(b) = 1; INSERT INTO h VALUES (4,
//!       'ran'); EXCEPTION WHEN others THEN INSERT INTO h VALUES (4, 'refused'); END $$
//!   CREATE SCHEMA other
//!   SET search_path TO other
//!   UPDATE public.z SET a = a + 100 WHERE k > 0 OR length(b) = 1
//!   INSERT INTO public.z (a, k) SELECT count(*), 10 FROM public.e WHERE length(b) = 1
//!   DELETE FROM public.z WHERE k = 3 AND (k = 3 OR length(b) = 1)
//! ```
//!
//! The blocks tell what 9.1.0 refused before a row as well: a name nothing
//! answers to and an aggregate in a WHERE, in a SELECT but not in a DELETE.

use std::path::Path;

use crate::e2e_comments_920::copy_dir;
use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_error_position_900::{at, refused};
use crate::e2e_table_locks_920::{ok, unique_dir};

const NO_LENGTH: &str = "42883 function length(integer) does not exist";
const NO_EQ: &str = "42883 operator does not exist: integer = text";

/// A statement of the log, what a client is refused with, and the text the
/// error points at.
const REFUSED: &[(&str, &str, &str)] = &[
    (
        "UPDATE z SET a = a + 1 WHERE k > 0 OR length(b) = 1",
        NO_LENGTH,
        "length(",
    ),
    ("UPDATE z SET a = a + 2 WHERE k > 0 OR b = t", NO_EQ, "= t"),
    (
        "UPDATE z SET a = a + 4 WHERE k > 0 OR t - 1 = 2",
        "42883 operator does not exist: text - integer",
        "- 1 =",
    ),
    (
        "UPDATE z SET a = a + 8 WHERE k > 0 OR b || a = 3",
        "42883 operator does not exist: integer || integer",
        "|| a",
    ),
    (
        "UPDATE z SET a = a + 16 WHERE k > 0 OR (b COLLATE \"C\") = t",
        "42804 collations are not supported by type integer",
        "COLLATE",
    ),
    (
        "UPDATE z SET a = a + 32 WHERE k > 0 OR b IN ('q')",
        "22P02 invalid input syntax for type integer: \"q\"",
        "'q'",
    ),
    (
        "UPDATE z SET a = a + 64 WHERE k > 0 OR b IN (SELECT t FROM e)",
        NO_EQ,
        "= a",
    ),
    (
        "UPDATE z SET a = a + 128 WHERE k > 0 OR -t = 1",
        "42883 operator does not exist: - text",
        "-t",
    ),
    (
        "UPDATE z SET a = a + 256 WHERE k > 0 OR p1(t) = 1",
        "42883 function p1(text) does not exist",
        "p1(",
    ),
    (
        "UPDATE z SET a = a + 512 WHERE k > 0 OR nosuchfn(b) = 1",
        "42883 function nosuchfn(integer) does not exist",
        "nosuchfn(",
    ),
    (
        "UPDATE z SET a = a + 1024 WHERE k > 0 OR sum(b) = 1",
        "42803 aggregate functions are not allowed in WHERE",
        "sum(",
    ),
    (
        "UPDATE z SET a = a + 2048 WHERE k > 0 OR t COLLATE nosuch = 'x'",
        "42704 collation \"nosuch\" for encoding \"UTF8\" does not exist",
        "COLLATE",
    ),
    (
        "DELETE FROM z WHERE k = 2 AND (k = 2 OR length(b) = 1)",
        NO_LENGTH,
        "length(",
    ),
    (
        "DELETE FROM e WHERE b",
        "42804 argument of WHERE must be type boolean, not type integer",
        "b",
    ),
    (
        "INSERT INTO z (a, k) SELECT count(length(b)), 4 FROM e",
        NO_LENGTH,
        "length(",
    ),
    (
        "INSERT INTO z (a, k) SELECT '9'::text, 6",
        "42804 column \"a\" is of type integer but expression is of type text",
        "'9'",
    ),
    (
        "INSERT INTO z (a, k) SELECT count(public.length(b)), 7 FROM e",
        "42883 function public.length(integer) does not exist",
        "public.",
    ),
    (
        "WITH q AS (SELECT length(b) AS l FROM e) INSERT INTO z (a, k) SELECT count(l), 8 FROM q",
        NO_LENGTH,
        "length(",
    ),
    (
        "INSERT INTO u VALUES (1, 5) ON CONFLICT (id) DO UPDATE SET n = u.n + excluded.n \
         WHERE u.id = 1 OR length(u.n) = 1",
        NO_LENGTH,
        "length(",
    ),
    (
        "INSERT INTO u VALUES (1, 5) ON CONFLICT (id) DO UPDATE SET n = n + 10",
        "42702 column reference \"n\" is ambiguous",
        "n + 10",
    ),
    (
        "MERGE INTO m USING z ON m.id = z.k WHEN MATCHED AND length(1) = 1 THEN DELETE",
        NO_LENGTH,
        "length(",
    ),
    (
        "CREATE TABLE ct2 AS SELECT a, 1 AS l FROM z WHERE k > 0 OR length(b) = 1",
        NO_LENGTH,
        "length(",
    ),
    (
        "INSERT INTO public.z (a, k) SELECT count(*), 10 FROM public.e WHERE length(b) = 1",
        NO_LENGTH,
        "length(",
    ),
];

#[test]
fn an_older_log_replays_what_this_release_refuses_before_a_row() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/replay-resolution/910-wal-operand-refusals");
    let dir = unique_dir();
    copy_dir(&fixture, &dir);
    let (child, _) = start(&dir);
    let mut child = across_restarts(&dir, child, |s| {
        let list = |t: &str, k: &str, v: &str| {
            format!("SELECT string_agg({k} || ':' || {v}, ',' ORDER BY {k}, {v}) FROM {t}")
        };
        // what 9.1.0 answered before it was killed
        assert_eq!(
            one(s, &list("z", "k", "a")),
            "1:4195,4:100,5:102,6:110,7:100,8:100,9:107,10:0"
        );
        assert_eq!(one(s, &list("u", "id", "n")), "1:16");
        assert_eq!(one(s, &list("m", "id", "n")), "1:7");
        assert_eq!(
            one(s, &list("ct", "a", "l")),
            "0:1,0:1,0:1,1:1,2:1,7:1,10:1,4095:1"
        );
        assert_eq!(
            one(s, &list("h", "n", "how")),
            "1:ran,2:ran,3:refused,4:refused"
        );
        assert_eq!(one(s, "SELECT count(*) FROM spg_wal_quarantine"), "0");
        for (sql, want, needle) in REFUSED {
            let (code, message, position) = refused(s, sql);
            assert_eq!(format!("{code} {message}"), *want, "{sql}");
            assert_eq!(position, Some(at(sql, needle)), "{sql}");
        }
        ok(s, "SET search_path TO other");
        let off =
            "INSERT INTO public.z (a, k) SELECT count(*), 10 FROM public.e WHERE length(b) = 1";
        let (code, message, position) = refused(s, off);
        assert_eq!(format!("{code} {message}"), NO_LENGTH);
        assert_eq!(position, Some(at(off, "length(")));
        ok(s, "SET search_path TO public");
    });
    child.kill().unwrap();
    child.wait().unwrap();
}

/// The same with every relation written `public.` and `public` off the search
/// path. An unknown column committed there as well, in a branch of a SET,
/// DO UPDATE or RETURNING value no row took. The fixture is another log of
/// goliakk/spg:9.1.0, killed after these statements, before any checkpoint:
///
/// ```text
///   CREATE TABLE z (a int, b int, t text, k int)
///   INSERT INTO z VALUES (0, 2, 'x', 1), (0, 4, 'y', 2)
///   CREATE TABLE e (a int, b int, t text)
///   CREATE TABLE u (id int PRIMARY KEY, n int)
///   INSERT INTO u VALUES (1, 1)
///   CREATE TABLE lg (a int, b int)
///   CREATE TABLE h (n int, how text)
///   CREATE VIEW vz AS SELECT a, b, t, k FROM z
///   CREATE SCHEMA other
///   SET search_path TO other
///   UPDATE public.z SET a = COALESCE(a + 1, nosuchcol) WHERE k = 1
///   UPDATE public.z SET a = COALESCE(a + 2, length(b)) WHERE k = 1
///   UPDATE public.z SET a = COALESCE(a + 4, nosuchfn(b)) WHERE k = 1
///   UPDATE public.z SET a = a + 1 WHERE k = 2 RETURNING CASE WHEN true THEN 1 ELSE
///       nosuchcol END
///   UPDATE public.z SET a = a + 2 WHERE k = 2 RETURNING CASE WHEN true THEN 1 ELSE
///       length(b) END
///   UPDATE public.e SET a = 1 WHERE b
///   DELETE FROM public.e WHERE b
///   DELETE FROM public.e WHERE nosuchfn(b) = 1
///   DELETE FROM public.e WHERE length(b) = 1
///   DELETE FROM public.vz WHERE k = 99 AND length(b) = 1
///   INSERT INTO public.u VALUES (1, 5) ON CONFLICT (id) DO UPDATE SET n = CASE WHEN
///       true THEN u.n + 10 ELSE nosuchcol END
///   INSERT INTO public.u VALUES (1, 5) ON CONFLICT (id) DO UPDATE SET n = CASE WHEN
///       true THEN u.n + 20 ELSE length(excluded.n) END
///   INSERT INTO public.lg VALUES (0, 1) RETURNING CASE WHEN true THEN 1 ELSE
///       nosuchcol END
///   INSERT INTO public.lg VALUES (0, 2) RETURNING CASE WHEN true THEN 1 ELSE
///       length(b) END
///   UPDATE public.lg SET a = COALESCE(lg.a + 1, length(z.b)) FROM public.z WHERE z.k
///       = 1 AND lg.b = 1
///   UPDATE public.lg SET a = COALESCE(lg.a + 2, length(z.b)) FROM public.vz z WHERE
///       z.k = 1 AND lg.b = 2
///   UPDATE public.lg SET a = 18 FROM public.e WHERE length(e.b) = 1
///   DELETE FROM public.lg USING public.e WHERE length(e.b) = 1
///   INSERT INTO public.lg SELECT COALESCE(4, length(v.b)), 3 FROM public.vz v WHERE
///       v.k = 1
///   DO $$ BEGIN DELETE FROM public.e WHERE nosuchcol = 1; INSERT INTO public.h
///       VALUES (1, 'ran'); EXCEPTION WHEN others THEN INSERT INTO public.h VALUES
///       (1, 'refused'); END $$
///   DO $$ BEGIN DELETE FROM public.e WHERE nosuchfn(b) = 1; INSERT INTO public.h
///       VALUES (2, 'ran'); EXCEPTION WHEN others THEN INSERT INTO public.h VALUES
///       (2, 'refused'); END $$
///   DO $$ BEGIN DELETE FROM public.z WHERE k = 99 RETURNING nosuchcol; INSERT INTO
///       public.h VALUES (3, 'ran'); EXCEPTION WHEN others THEN INSERT INTO public.h
///       VALUES (3, 'refused'); END $$
/// ```
///
/// The blocks tell that 9.1.0 refused an unknown column in a WHERE, or as the
/// whole RETURNING, before a row, and ran a DELETE calling an unknown function.
#[test]
fn an_older_log_replays_what_it_wrote_with_public_off_the_path() {
    // the answers and positions of PostgreSQL 18.6
    let online = [
        (
            "UPDATE public.z SET a = COALESCE(a + 1, nosuchcol) WHERE k = 1",
            "42703 column \"nosuchcol\" does not exist",
            "41",
        ),
        (
            "DELETE FROM public.e WHERE nosuchfn(b) = 1",
            "42883 function nosuchfn(integer) does not exist",
            "28",
        ),
        (
            "DELETE FROM public.e WHERE b",
            "42804 argument of WHERE must be type boolean, not type integer",
            "28",
        ),
        (
            "DELETE FROM public.lg USING public.e WHERE length(e.b) = 1",
            NO_LENGTH,
            "44",
        ),
        (
            "DELETE FROM public.z WHERE k = 99 RETURNING nosuchcol",
            "42703 column \"nosuchcol\" does not exist",
            "45",
        ),
    ];
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/replay-resolution/910-wal-public-off-path");
    let dir = unique_dir();
    copy_dir(&fixture, &dir);
    let (child, _) = start(&dir);
    let mut child = across_restarts(&dir, child, |s| {
        let list = |t: &str, k: &str, v: &str| {
            format!("SELECT string_agg({k} || ':' || {v}, ',' ORDER BY {k}) FROM public.{t}")
        };
        // what 9.1.0 answered before it was killed
        assert_eq!(one(s, &list("z", "k", "a")), "1:7,2:3");
        assert_eq!(one(s, &list("u", "id", "n")), "1:31");
        assert_eq!(one(s, &list("lg", "b", "a")), "1:1,2:2,3:4");
        assert_eq!(one(s, &list("h", "n", "how")), "1:refused,2:ran,3:refused");
        assert_eq!(one(s, "SELECT count(*) FROM spg_wal_quarantine"), "0");
        ok(s, "SET search_path TO other");
        for (sql, want, at) in online {
            let (code, message, position) = refused(s, sql);
            assert_eq!(format!("{code} {message}"), want, "{sql}");
            assert_eq!(position.as_deref(), Some(at), "{sql}");
        }
        ok(s, "SET search_path TO public");
    });
    child.kill().unwrap();
    child.wait().unwrap();
}

/// The same with a table of the target's name in the schema on the path:
/// 9.1.0 dropped the written `public.` when it looked the columns up, so it
/// read `other.z` and refused each block's statement before a row. The
/// fixture is another log of goliakk/spg:9.1.0, killed after these
/// statements, before any checkpoint:
///
/// ```text
///   CREATE TABLE z (a int, b int)
///   INSERT INTO z VALUES (1, 2)
///   CREATE TABLE h (n int, how text)
///   CREATE SCHEMA other
///   CREATE TABLE other.z (q int)
///   SET search_path TO other
///   DO $$ BEGIN DELETE FROM public.z WHERE a = 1; INSERT INTO public.h VALUES (1,
///       'ran'); EXCEPTION WHEN others THEN INSERT INTO public.h VALUES (1,
///       'refused'); END $$
///   DO $$ BEGIN UPDATE public.z SET b = 3 WHERE a = 1; INSERT INTO public.h VALUES
///       (2, 'ran'); EXCEPTION WHEN others THEN INSERT INTO public.h VALUES (2,
///       'refused'); END $$
///   DO $$ BEGIN DELETE FROM public.z RETURNING a; INSERT INTO public.h VALUES (3,
///       'ran'); EXCEPTION WHEN others THEN INSERT INTO public.h VALUES (3,
///       'refused'); END $$
/// ```
///
/// A client's statement reads the table it names.
#[test]
fn an_older_log_reads_a_table_on_the_path_for_the_public_one_it_wrote() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/replay-resolution/910-wal-public-namesake");
    let dir = unique_dir();
    copy_dir(&fixture, &dir);
    let (child, _) = start(&dir);
    let mut child = across_restarts(&dir, child, |s| {
        // what 9.1.0 answered before it was killed
        assert_eq!(one(s, "SELECT a || ':' || b FROM public.z"), "1:2");
        assert_eq!(
            one(
                s,
                "SELECT string_agg(n || ':' || how, ',' ORDER BY n) FROM public.h"
            ),
            "1:refused,2:refused,3:refused"
        );
        assert_eq!(one(s, "SELECT count(*) FROM spg_wal_quarantine"), "0");
        ok(s, "SET search_path TO other");
        ok(s, "UPDATE public.z SET b = 2 WHERE a = 1 RETURNING a");
        let (code, message, _) = refused(s, "UPDATE public.z SET b = 2 WHERE q = 1");
        assert_eq!(
            format!("{code} {message}"),
            "42703 column \"q\" does not exist"
        );
        ok(s, "SET search_path TO public");
    });
    child.kill().unwrap();
    child.wait().unwrap();
}

/// The relation a block's error named: 9.1.0 looked up the names of a FROM,
/// then the queries among them, then those of the ONs, and under WITH
/// RECURSIVE no query written later. A view written `public.` was found with
/// `public` off the path. The fixture is another log of goliakk/spg:9.1.0,
/// killed after these statements, before any checkpoint:
///
/// ```text
///   CREATE TABLE z (a int)
///   CREATE TABLE r (k int, v int)
///   CREATE TABLE h (n int, how text)
///   CREATE VIEW v AS SELECT 1 AS x
///   DO $$ BEGIN INSERT INTO r SELECT 1, 1 FROM (SELECT 1 FROM n1) d, n2; EXCEPTION
///       WHEN others THEN INSERT INTO h VALUES (1, SQLERRM); END $$
///   DO $$ BEGIN INSERT INTO r SELECT 2, 1 FROM z JOIN z y ON EXISTS (SELECT 1 FROM
///       n1) JOIN (SELECT 1 FROM n2) d ON true; EXCEPTION WHEN others THEN INSERT
///       INTO h VALUES (2, SQLERRM); END $$
///   DO $$ BEGIN INSERT INTO r WITH RECURSIVE p AS (SELECT x FROM q), q AS (SELECT 1
///       AS x) SELECT 3, 1 FROM nosuch; EXCEPTION WHEN others THEN INSERT INTO h
///       VALUES (3, SQLERRM); END $$
///   CREATE SCHEMA other
///   SET search_path TO other
///   INSERT INTO public.r SELECT 4, x FROM public.v
///   INSERT INTO public.r SELECT a, 1 FROM (SELECT DISTINCT a FROM (... (SELECT 5 AS
///       a) d ...) d) d
/// ```
///
/// The last one nests 30 queries: each is looked up once, or the start does
/// not end.
#[test]
fn an_older_log_keeps_the_missing_relation_its_errors_named() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/replay-resolution/910-wal-missing-relations");
    let dir = unique_dir();
    copy_dir(&fixture, &dir);
    let (child, _) = start(&dir);
    let mut child = across_restarts(&dir, child, |s| {
        // what 9.1.0 answered before it was killed
        assert_eq!(
            one(
                s,
                "SELECT string_agg(k || ':' || v, ',' ORDER BY k) FROM public.r"
            ),
            "4:1,5:1"
        );
        assert_eq!(
            one(
                s,
                "SELECT string_agg(n || ':' || how, ',' ORDER BY n) FROM public.h"
            ),
            "1:relation \"n2\" does not exist,2:relation \"n2\" does not exist,\
             3:relation \"q\" does not exist"
        );
        assert_eq!(one(s, "SELECT count(*) FROM spg_wal_quarantine"), "0");
    });
    child.kill().unwrap();
    child.wait().unwrap();
}
