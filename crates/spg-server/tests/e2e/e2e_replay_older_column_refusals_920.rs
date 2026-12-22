//! The log of e2e_replay_older_operand_refusals_920.rs, for the names a
//! statement reads and the counts it gives: 9.1.0 looked most of them up
//! where a row reached them, so statements this release refuses before a row
//! committed there. They replay to what 9.1.0 answered, and the same text
//! from a client is still refused.
//!
//! The fixture is the log goliakk/spg:9.1.0 left when killed after these
//! statements, before any checkpoint; the values below are what it answered
//! just before:
//!
//! ```text
//!   CREATE TABLE z (a int, b int, t text, k int)
//!   INSERT INTO z VALUES (0, 2, 'x', 1), (0, 4, 'y', 2)
//!   CREATE TABLE e (a int, b int, t text)
//!   CREATE TABLE w (a int, b int)
//!   INSERT INTO w VALUES (1, 20)
//!   CREATE TABLE u (id int PRIMARY KEY, n int)
//!   INSERT INTO u VALUES (1, 1)
//!   CREATE TABLE m (id int, n int)
//!   INSERT INTO m VALUES (1, 0), (2, 0)
//!   CREATE TABLE g (id int GENERATED ALWAYS AS IDENTITY, a int)
//!   INSERT INTO g (a) VALUES (1)
//!   CREATE TABLE r (k int, v int)
//!   CREATE TABLE h (n int, how text)
//!   CREATE VIEW v AS SELECT a, b, k FROM z
//!   CREATE FUNCTION f() RETURNS bigint LANGUAGE sql AS 'SELECT count(*) FROM e WHERE
//!       nosuch = 1'
//!   CREATE VIEW dup AS SELECT a, a FROM e
//!   CREATE INDEX ix ON e (a) WHERE nosuch IS NULL
//!   UPDATE z SET a = a + 1 WHERE k > 0 OR nosuch IS NULL
//!   UPDATE z SET a = a + 2 WHERE k > 0 OR nosuch IN (1, 2)
//!   UPDATE z SET a = a + 4 WHERE k > 0 OR nosuchtab.a IS NULL
//!   DELETE FROM e WHERE EXISTS (SELECT 1 FROM w WHERE nosuch = 1)
//!   UPDATE z SET a = z.a + 16 FROM w WHERE b = 20
//!   UPDATE z SET a = a + 32, a = a + 64 WHERE k = 2
//!   UPDATE v SET a = a + 128 WHERE k > 0 OR nosuch IS NULL
//!   UPDATE z SET a = a + 256 WHERE k > 0 RETURNING k > 0 OR nosuch IS NULL
//!   UPDATE e SET a = nosuch IS NULL
//!   DELETE FROM z USING w WHERE z.k = 2 AND b = 20
//!   DELETE FROM v WHERE k = 99 AND nosuch IS NULL
//!   INSERT INTO r (k) SELECT a, b FROM e
//!   INSERT INTO r (k, v) SELECT a FROM e
//!   INSERT INTO r (k) SELECT a FROM e RETURNING nosuch
//!   INSERT INTO r SELECT 1, count(*) FROM e x CROSS JOIN e y WHERE a = 1
//!   INSERT INTO r SELECT 2, count(*) FROM z GROUP BY (k > 0 OR EXISTS (SELECT 1 FROM w
//!       WHERE nosuch = 1))
//!   INSERT INTO r SELECT * FROM (SELECT 3 AS k, a AS v FROM z) q ORDER BY 5
//!   INSERT INTO r SELECT 4, count(*) FROM e GROUP BY t HAVING nosuch IS NULL
//!   INSERT INTO r SELECT 5, x.a FROM e x JOIN w y ON y.a = 1 OR nosuch IS NULL
//!   INSERT INTO r SELECT 6, count(*) FROM e WHERE other.e.a = 1
//!   INSERT INTO r SELECT 7, count(*) FROM (SELECT a FROM e) q WHERE q.nosuch IS NULL
//!   INSERT INTO r SELECT 8, nextval('nosuchseq') FROM e
//!   WITH q AS (SELECT a FROM e WHERE nosuch IS NULL) INSERT INTO r SELECT 9, count(*)
//!       FROM q
//!   CREATE TABLE ct AS SELECT count(*) AS n FROM e WHERE nosuch IS NULL
//!   INSERT INTO u VALUES (2, 2) ON CONFLICT (id) DO UPDATE SET nosuch = 1
//!   INSERT INTO u VALUES (1, 5) ON CONFLICT (id) DO UPDATE SET n = 9 WHERE u.id = 1 OR
//!       nosuch IS NULL
//!   MERGE INTO m USING z ON m.id = z.k AND (m.id > 0 OR EXISTS (SELECT 1 FROM w WHERE
//!       nosuch = 1)) WHEN MATCHED THEN UPDATE SET n = 7
//!   MERGE INTO m USING e ON m.id = e.a WHEN NOT MATCHED THEN INSERT VALUES (1, 1, 1)
//!   UPDATE g SET id = 5
//!   DO $$ BEGIN DELETE FROM e WHERE nosuch = 1; INSERT INTO h VALUES (1, 'ran');
//!       EXCEPTION WHEN others THEN INSERT INTO h VALUES (1, 'refused'); END $$
//!   DO $$ BEGIN DELETE FROM e WHERE nosuch IS NULL; INSERT INTO h VALUES (2, 'ran');
//!       EXCEPTION WHEN others THEN INSERT INTO h VALUES (2, 'refused'); END $$
//!   DO $$ BEGIN UPDATE e SET b = b FROM w; INSERT INTO h VALUES (3, 'ran'); EXCEPTION
//!       WHEN others THEN INSERT INTO h VALUES (3, 'refused'); END $$
//!   DO $$ BEGIN UPDATE e SET a = a RETURNING old.a; INSERT INTO h VALUES (4, 'ran');
//!       EXCEPTION WHEN others THEN INSERT INTO h VALUES (4, 'refused'); END $$
//!   ALTER TABLE m ALTER COLUMN n SET DEFAULT 'x'
//!   DO $$ BEGIN DELETE FROM e WHERE other.e.a = 1; INSERT INTO h VALUES (5, 'ran');
//!       EXCEPTION WHEN others THEN INSERT INTO h VALUES (5, 'refused'); END $$
//!   DO $$ BEGIN INSERT INTO r SELECT 10, x.a FROM z x CROSS JOIN z y WHERE (x.k > 0 OR
//!       ROW(a, 1) = ROW(1, 1)); INSERT INTO h VALUES (6, 'ran'); EXCEPTION WHEN others
//!       THEN INSERT INTO h VALUES (6, 'refused'); END $$
//!   DO $$ DECLARE i int; BEGIN SELECT x.a INTO i FROM z x CROSS JOIN z y WHERE (x.k >
//!       0 OR ROW(a, 1) = ROW(1, 1)); INSERT INTO h VALUES (7, 'ran'); EXCEPTION WHEN
//!       others THEN INSERT INTO h VALUES (7, 'refused'); END $$
//!   DO $$ DECLARE i int; BEGIN FOR i IN SELECT x.a FROM z x CROSS JOIN z y WHERE (x.k
//!       > 0 OR ROW(a, 1) = ROW(1, 1)) LOOP NULL; END LOOP; INSERT INTO h VALUES (8,
//!       'ran'); EXCEPTION WHEN others THEN INSERT INTO h VALUES (8, 'refused'); END $$
//!   CREATE FUNCTION rq() RETURNS SETOF int LANGUAGE plpgsql AS $f$ BEGIN RETURN QUERY
//!       SELECT x.a FROM z x CROSS JOIN z y WHERE (x.k > 0 OR ROW(a, 1) = ROW(1, 1));
//!       END $f$
//!   DO $$ BEGIN PERFORM * FROM rq(); INSERT INTO h VALUES (9, 'ran'); EXCEPTION WHEN
//!       others THEN INSERT INTO h VALUES (9, 'refused'); END $$
//!   DO $$ BEGIN INSERT INTO r SELECT 11, x.a FROM e x CROSS JOIN e y WHERE ROW(a, 1) =
//!       ROW(1, 1); INSERT INTO h VALUES (10, 'ran'); EXCEPTION WHEN others THEN INSERT
//!       INTO h VALUES (10, 'refused'); END $$
//!   DO $$ BEGIN INSERT INTO r SELECT 12, x.a FROM z x CROSS JOIN z y WHERE (x.k > 0 OR
//!       ROW(a, (SELECT 1)) = ROW(1, 1)); INSERT INTO h VALUES (11, 'ran'); EXCEPTION
//!       WHEN others THEN INSERT INTO h VALUES (11, 'refused'); END $$
//!   CREATE SCHEMA o
//!   CREATE TABLE o.e (a int)
//!   INSERT INTO o.e VALUES (1)
//!   DO $$ BEGIN INSERT INTO r SELECT 13, public.e.a FROM o.e; INSERT INTO h VALUES
//!       (12, 'ran'); EXCEPTION WHEN others THEN INSERT INTO h VALUES (12, 'refused');
//!       END $$
//!   DO $$ BEGIN INSERT INTO r SELECT DISTINCT ON ((a, b) = (1, 2)) 14, a FROM w ORDER
//!       BY (a, b) = (1, 2); INSERT INTO h VALUES (13, 'ran'); EXCEPTION WHEN others
//!       THEN INSERT INTO h VALUES (13, 'refused'); END $$
//! ```
//!
//! The blocks tell apart what 9.1.0 refused, which it must be again, from
//! what ran: a name before a row (1 and 3) or left to one (2, 4 and 5), an
//! ambiguous name of a row comparison behind a short circuit, read when the
//! first row came (6 to 9 and 11, over no row 10), a written `public`
//! over another schema's table (12), and a row comparison that is both the
//! DISTINCT ON key and the ORDER BY item (13).

use std::path::Path;

use crate::e2e_comments_920::copy_dir;
use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_error_position_900::{at, refused};
use crate::e2e_table_locks_920::unique_dir;

const NO_COLUMN: &str = "42703 column \"nosuch\" does not exist";
const AMBIGUOUS_B: &str = "42702 column reference \"b\" is ambiguous";

/// A statement of the log, what a client is refused with, and the text the
/// error points at, empty where it points at none.
const REFUSED: &[(&str, &str, &str)] = &[
    (
        "CREATE VIEW dup AS SELECT a, a FROM e",
        "42701 column \"a\" specified more than once",
        "",
    ),
    (
        "CREATE INDEX ix ON e (a) WHERE nosuch IS NULL",
        NO_COLUMN,
        "nosuch",
    ),
    (
        "UPDATE z SET a = a + 1 WHERE k > 0 OR nosuch IS NULL",
        NO_COLUMN,
        "nosuch",
    ),
    (
        "UPDATE z SET a = a + 2 WHERE k > 0 OR nosuch IN (1, 2)",
        NO_COLUMN,
        "nosuch",
    ),
    (
        "UPDATE z SET a = a + 4 WHERE k > 0 OR nosuchtab.a IS NULL",
        "42P01 missing FROM-clause entry for table \"nosuchtab\"",
        "nosuchtab",
    ),
    (
        "DELETE FROM e WHERE EXISTS (SELECT 1 FROM w WHERE nosuch = 1)",
        NO_COLUMN,
        "nosuch",
    ),
    (
        "UPDATE z SET a = z.a + 16 FROM w WHERE b = 20",
        AMBIGUOUS_B,
        "b = 20",
    ),
    (
        "UPDATE z SET a = a + 32, a = a + 64 WHERE k = 2",
        "42601 multiple assignments to same column \"a\"",
        "",
    ),
    (
        "UPDATE v SET a = a + 128 WHERE k > 0 OR nosuch IS NULL",
        NO_COLUMN,
        "nosuch",
    ),
    (
        "UPDATE z SET a = a + 256 WHERE k > 0 RETURNING k > 0 OR nosuch IS NULL",
        NO_COLUMN,
        "nosuch",
    ),
    ("UPDATE e SET a = nosuch IS NULL", NO_COLUMN, "nosuch"),
    (
        "DELETE FROM z USING w WHERE z.k = 2 AND b = 20",
        AMBIGUOUS_B,
        "b = 20",
    ),
    (
        "DELETE FROM v WHERE k = 99 AND nosuch IS NULL",
        NO_COLUMN,
        "nosuch",
    ),
    (
        "INSERT INTO r (k) SELECT a, b FROM e",
        "42601 INSERT has more expressions than target columns",
        "b FROM",
    ),
    (
        "INSERT INTO r (k, v) SELECT a FROM e",
        "42601 INSERT has more target columns than expressions",
        "v)",
    ),
    (
        "INSERT INTO r (k) SELECT a FROM e RETURNING nosuch",
        NO_COLUMN,
        "nosuch",
    ),
    (
        "INSERT INTO r SELECT 1, count(*) FROM e x CROSS JOIN e y WHERE a = 1",
        "42702 column reference \"a\" is ambiguous",
        "a = 1",
    ),
    (
        "INSERT INTO r SELECT 2, count(*) FROM z GROUP BY (k > 0 OR EXISTS (SELECT 1 \
         FROM w WHERE nosuch = 1))",
        NO_COLUMN,
        "nosuch",
    ),
    (
        "INSERT INTO r SELECT * FROM (SELECT 3 AS k, a AS v FROM z) q ORDER BY 5",
        "42P10 ORDER BY position 5 is not in select list",
        "5",
    ),
    (
        "INSERT INTO r SELECT 4, count(*) FROM e GROUP BY t HAVING nosuch IS NULL",
        NO_COLUMN,
        "nosuch",
    ),
    (
        "INSERT INTO r SELECT 5, x.a FROM e x JOIN w y ON y.a = 1 OR nosuch IS NULL",
        NO_COLUMN,
        "nosuch",
    ),
    (
        "INSERT INTO r SELECT 6, count(*) FROM e WHERE other.e.a = 1",
        "42P01 invalid reference to FROM-clause entry for table \"e\"",
        "other.",
    ),
    (
        "INSERT INTO r SELECT 7, count(*) FROM (SELECT a FROM e) q WHERE q.nosuch IS NULL",
        "42703 column q.nosuch does not exist",
        "q.nosuch",
    ),
    (
        "INSERT INTO r SELECT 8, nextval('nosuchseq') FROM e",
        "42P01 relation \"nosuchseq\" does not exist",
        "'nosuchseq'",
    ),
    (
        "WITH q AS (SELECT a FROM e WHERE nosuch IS NULL) INSERT INTO r SELECT 9, \
         count(*) FROM q",
        NO_COLUMN,
        "nosuch",
    ),
    (
        "INSERT INTO u VALUES (2, 2) ON CONFLICT (id) DO UPDATE SET nosuch = 1",
        "42703 column \"nosuch\" of relation \"u\" does not exist",
        "nosuch",
    ),
    (
        "INSERT INTO u VALUES (1, 5) ON CONFLICT (id) DO UPDATE SET n = 9 WHERE u.id = \
         1 OR nosuch IS NULL",
        NO_COLUMN,
        "nosuch",
    ),
    (
        "MERGE INTO m USING z ON m.id = z.k AND (m.id > 0 OR EXISTS (SELECT 1 FROM w \
         WHERE nosuch = 1)) WHEN MATCHED THEN UPDATE SET n = 7",
        NO_COLUMN,
        "nosuch",
    ),
    (
        "MERGE INTO m USING e ON m.id = e.a WHEN NOT MATCHED THEN INSERT VALUES (1, 1, 1)",
        "42601 INSERT has more expressions than target columns",
        "1)",
    ),
    (
        "UPDATE g SET id = 5",
        "428C9 column \"id\" can only be updated to DEFAULT",
        "",
    ),
    (
        "ALTER TABLE m ALTER COLUMN n SET DEFAULT 'x'",
        "22P02 invalid input syntax for type integer: \"x\"",
        "",
    ),
];

#[test]
fn an_older_log_replays_the_names_only_a_row_would_have_read() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/replay-resolution/910-wal-column-refusals");
    let dir = unique_dir();
    copy_dir(&fixture, &dir);
    let (child, _) = start(&dir);
    let mut child = across_restarts(&dir, child, |s| {
        let list = |t: &str, k: &str, v: &str| {
            format!("SELECT string_agg({k} || ':' || {v}, ',' ORDER BY {k}, {v}) FROM {t}")
        };
        // what 9.1.0 answered before it was killed
        assert_eq!(one(s, &list("z", "k", "a")), "1:407");
        assert_eq!(
            one(s, &list("r", "k", "v")),
            "1:0,2:1,3:407,6:0,7:0,9:0,14:1"
        );
        assert_eq!(one(s, &list("u", "id", "n")), "1:9,2:2");
        assert_eq!(one(s, &list("m", "id", "n")), "1:7,2:0");
        assert_eq!(one(s, &list("g", "id", "a")), "5:1");
        assert_eq!(one(s, "SELECT n FROM ct"), "0");
        assert_eq!(
            one(s, &list("h", "n", "how")),
            "1:refused,2:ran,3:refused,4:ran,5:ran,6:refused,7:refused,8:refused,9:refused,\
             10:ran,11:refused,12:refused,13:ran"
        );
        assert_eq!(one(s, "SELECT count(*) FROM spg_wal_quarantine"), "0");
        for (sql, want, needle) in REFUSED {
            let (code, message, position) = refused(s, sql);
            assert_eq!(format!("{code} {message}"), *want, "{sql}");
            let points = (!needle.is_empty()).then(|| at(sql, needle));
            assert_eq!(position, points, "{sql}");
        }
    });
    child.kill().unwrap();
    child.wait().unwrap();
}
