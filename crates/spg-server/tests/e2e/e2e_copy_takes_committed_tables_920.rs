//! 9.2.0 — a transaction that ran DDL leaves the tables of other sessions
//! to them.
//!
//! After its first DDL a transaction works on a copy of the database. A
//! table another session made after that was recorded in the copy as the
//! transaction's own once a statement had brought the copy up to date, and
//! so was any table `CREATE TABLE IF NOT EXISTS` found and skipped: COMMIT
//! then put the copy's table over the committed one. A dropped table came
//! back, a column and rows committed meanwhile were gone, and a server did
//! not start again. Expected: PostgreSQL 18.6 with the same interleavings.

use crate::e2e_drop_column_920::{across_restarts, start};
use crate::e2e_table_locks_920::{connect, ok, q, unique_dir};

const READ_COMMITTED: &str = "BEGIN";
const REPEATABLE_READ: &str = "BEGIN ISOLATION LEVEL REPEATABLE READ";
const BOTH: &[&str] = &[READ_COMMITTED, REPEATABLE_READ];

const NO_B: Result<&[&str], &str> = Err("42P01 relation \"b\" does not exist");

/// A line of a scene, and what it answers when that is checked.
type Step = (&'static str, Option<&'static [&'static str]>);

/// What a query answers at the end.
type Answer = (&'static str, Result<&'static [&'static str], &'static str>);

/// `before` runs first. In `steps` a line starts with `A: ` when the
/// transaction sends it and with `B: ` when another session does.
/// `relations` is what `pg_class` lists in the end.
struct Scene {
    before: &'static [&'static str],
    steps: &'static [Step],
    relations: &'static [&'static str],
    answers: &'static [Answer],
}

/// The scene at each level, its end asked for live, after a hard stop and
/// after another from a checkpoint.
fn play(levels: &[&str], scene: &Scene) {
    for level in levels {
        let dir = unique_dir();
        let (child, mut a) = start(&dir);
        let addr = std::fs::read_to_string(dir.join("addr")).unwrap();
        let mut b = connect(&addr);
        for sql in scene.before {
            ok(&mut b, sql);
        }
        ok(&mut a, level);
        for (line, answer) in scene.steps {
            let (who, sql) = line.split_once(": ").unwrap();
            let rows = ok(if who == "A" { &mut a } else { &mut b }, sql);
            if let Some(expected) = answer {
                assert_eq!(rows, *expected, "{line} under {level}");
            }
        }
        ok(&mut a, "COMMIT");
        let mut child = across_restarts(&dir, child, |s| {
            let listed = ok(
                s,
                "SELECT relname FROM pg_class WHERE relnamespace = 'public'::regnamespace \
                 ORDER BY relname",
            );
            assert_eq!(listed, scene.relations, "pg_class under {level}");
            for (sql, expected) in scene.answers {
                let rows = q(s, sql);
                let rows = rows
                    .as_ref()
                    .map(|r| r.iter().map(String::as_str).collect::<Vec<_>>());
                assert_eq!(
                    rows.as_deref().map_err(|e| e.as_str()),
                    *expected,
                    "{sql} under {level}"
                );
            }
        });
        child.kill().unwrap();
        child.wait().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[test]
fn a_table_dropped_elsewhere_stays_dropped() {
    play(
        BOTH,
        &Scene {
            before: &[],
            steps: &[
                ("A: CREATE TABLE x (i int)", None),
                ("B: CREATE TABLE b (z int)", None),
                ("B: INSERT INTO b VALUES (9)", None),
                ("A: SELECT 1", None),
                ("B: DROP TABLE b", None),
            ],
            relations: &["x"],
            answers: &[("SELECT * FROM b", NO_B)],
        },
    );
}

#[test]
fn a_table_renamed_elsewhere_has_its_new_name_only() {
    play(
        BOTH,
        &Scene {
            before: &[],
            steps: &[
                ("A: CREATE TABLE x (i int)", None),
                ("B: CREATE TABLE b (z int)", None),
                ("B: INSERT INTO b VALUES (9)", None),
                ("A: SELECT 1", None),
                ("B: ALTER TABLE b RENAME TO b2", None),
            ],
            relations: &["b2", "x"],
            answers: &[("SELECT * FROM b", NO_B), ("SELECT * FROM b2", Ok(&["9"]))],
        },
    );
}

#[test]
fn a_column_and_rows_added_elsewhere_stay() {
    play(
        BOTH,
        &Scene {
            before: &[],
            steps: &[
                ("A: CREATE TABLE x (i int)", None),
                ("B: CREATE TABLE b (z int)", None),
                ("B: INSERT INTO b VALUES (9)", None),
                ("A: SELECT 1", None),
                ("B: ALTER TABLE b ADD COLUMN c int", None),
                ("B: INSERT INTO b VALUES (10, 11)", None),
            ],
            relations: &["b", "x"],
            answers: &[("SELECT * FROM b ORDER BY 1", Ok(&["9|NULL", "10|11"]))],
        },
    );
}

#[test]
fn rows_added_elsewhere_stay() {
    play(
        BOTH,
        &Scene {
            before: &[],
            steps: &[
                ("A: CREATE TABLE x (i int)", None),
                ("B: CREATE TABLE b (z int)", None),
                ("A: SELECT 1", None),
                ("B: INSERT INTO b VALUES (9)", None),
            ],
            relations: &["b", "x"],
            answers: &[("SELECT * FROM b", Ok(&["9"]))],
        },
    );
}

#[test]
fn a_table_dropped_and_made_again_elsewhere_is_the_new_one() {
    play(
        BOTH,
        &Scene {
            before: &["CREATE TABLE b (z int)", "INSERT INTO b VALUES (7)"],
            steps: &[
                ("A: CREATE TABLE x (i int)", None),
                ("B: DROP TABLE b", None),
                ("A: SELECT 1", None),
                ("B: CREATE TABLE b (w int)", None),
                ("B: INSERT INTO b VALUES (9)", None),
                ("A: SELECT 1", None),
            ],
            relations: &["b", "x"],
            answers: &[("SELECT w FROM b", Ok(&["9"]))],
        },
    );
}

// at REPEATABLE READ the block does not see that the name is taken and
// makes a table of its own, so the next four are for READ COMMITTED

#[test]
fn a_new_table_skipped_by_if_not_exists_and_dropped_elsewhere_stays_dropped() {
    play(
        &[READ_COMMITTED],
        &Scene {
            before: &[],
            steps: &[
                ("A: CREATE TABLE x (i int)", None),
                ("B: CREATE TABLE b (z int)", None),
                ("B: INSERT INTO b VALUES (9)", None),
                ("A: CREATE TABLE IF NOT EXISTS b (i int)", None),
                ("B: DROP TABLE b", None),
            ],
            relations: &["x"],
            answers: &[("SELECT * FROM b", NO_B)],
        },
    );
}

#[test]
fn a_new_table_skipped_by_if_not_exists_keeps_what_others_add() {
    play(
        &[READ_COMMITTED],
        &Scene {
            before: &[],
            steps: &[
                ("A: CREATE TABLE x (i int)", None),
                ("B: CREATE TABLE b (z int)", None),
                ("B: INSERT INTO b VALUES (9)", None),
                ("A: CREATE TABLE IF NOT EXISTS b (i int)", None),
                ("B: ALTER TABLE b ADD COLUMN c int", None),
                ("B: INSERT INTO b VALUES (10, 11)", None),
            ],
            relations: &["b", "x"],
            answers: &[("SELECT * FROM b ORDER BY 1", Ok(&["9|NULL", "10|11"]))],
        },
    );
}

#[test]
fn the_block_reads_what_others_add_to_a_table_it_skipped() {
    play(
        &[READ_COMMITTED],
        &Scene {
            before: &[],
            steps: &[
                ("A: CREATE TABLE x (i int)", None),
                ("B: CREATE TABLE b (z int)", None),
                ("B: INSERT INTO b VALUES (9)", None),
                ("A: CREATE TABLE IF NOT EXISTS b (i int)", None),
                ("B: ALTER TABLE b ADD COLUMN c int", None),
                ("B: INSERT INTO b VALUES (10, 11)", None),
                ("A: SELECT * FROM b ORDER BY 1", Some(&["9|NULL", "10|11"])),
            ],
            relations: &["b", "x"],
            answers: &[("SELECT * FROM b ORDER BY 1", Ok(&["9|NULL", "10|11"]))],
        },
    );
}

#[test]
fn rows_the_block_and_others_write_to_a_table_it_skipped_all_stay() {
    play(
        &[READ_COMMITTED],
        &Scene {
            before: &[],
            steps: &[
                ("A: CREATE TABLE x (i int)", None),
                ("B: CREATE TABLE b (z int)", None),
                ("B: INSERT INTO b VALUES (9)", None),
                ("A: CREATE TABLE IF NOT EXISTS b (i int)", None),
                ("A: INSERT INTO b VALUES (1)", None),
                ("B: INSERT INTO b VALUES (10)", None),
            ],
            relations: &["b", "x"],
            answers: &[("SELECT * FROM b ORDER BY 1", Ok(&["1", "9", "10"]))],
        },
    );
}

#[test]
fn an_older_table_skipped_by_if_not_exists_keeps_the_rows_of_others() {
    play(
        BOTH,
        &Scene {
            before: &[
                "CREATE TABLE b (id serial PRIMARY KEY, z int UNIQUE)",
                "INSERT INTO b (z) VALUES (7)",
            ],
            steps: &[
                ("A: CREATE TABLE IF NOT EXISTS b (i int)", None),
                ("B: INSERT INTO b (z) VALUES (9)", None),
            ],
            relations: &["b", "b_id_seq", "b_pkey", "b_z_key"],
            answers: &[("SELECT * FROM b ORDER BY 1", Ok(&["1|7", "2|9"]))],
        },
    );
}

#[test]
fn an_older_table_skipped_by_if_not_exists_keeps_the_column_of_others() {
    play(
        BOTH,
        &Scene {
            before: &["CREATE TABLE b (z int)", "INSERT INTO b VALUES (7)"],
            steps: &[
                ("A: CREATE TABLE IF NOT EXISTS b (i int)", None),
                ("B: ALTER TABLE b ADD COLUMN c int", None),
                ("B: INSERT INTO b VALUES (10, 11)", None),
            ],
            relations: &["b"],
            answers: &[("SELECT * FROM b ORDER BY 1", Ok(&["7|NULL", "10|11"]))],
        },
    );
}

#[test]
fn an_older_table_skipped_by_if_not_exists_and_dropped_elsewhere_stays_dropped() {
    play(
        BOTH,
        &Scene {
            before: &["CREATE TABLE b (z int)", "INSERT INTO b VALUES (7)"],
            steps: &[
                ("A: CREATE TABLE IF NOT EXISTS b (i int)", None),
                ("B: DROP TABLE b", None),
            ],
            relations: &[],
            answers: &[("SELECT * FROM b", NO_B)],
        },
    );
}

/// Each copy of the catalog numbers its tables by itself, so the table made
/// here and the one made elsewhere have one number. The names and the
/// sequence of the new one are stored all the same: `LIKE` copies the stored
/// name, and a number drawn by an INSERT that fails is not drawn again.
#[test]
fn a_table_made_beside_a_new_one_of_others_has_its_names_and_sequence() {
    for level in BOTH {
        let dir = unique_dir();
        let (mut child, mut a) = start(&dir);
        let mut b = connect(&std::fs::read_to_string(dir.join("addr")).unwrap());
        ok(&mut a, level);
        ok(&mut a, "CREATE SEQUENCE q");
        ok(&mut b, "CREATE TABLE t (z int)");
        ok(
            &mut a,
            "CREATE TEMP TABLE t (id serial, n int CHECK (n > 0))",
        );
        ok(&mut a, "CREATE TEMP TABLE u (LIKE t INCLUDING CONSTRAINTS)");
        let named = "SELECT conname FROM pg_constraint \
                     WHERE contype = 'c' AND conrelid = 'u'::regclass";
        assert_eq!(ok(&mut a, named), ["t_n_check"], "under {level}");
        ok(&mut a, "COMMIT");
        let refused = q(&mut a, "INSERT INTO t (n) VALUES (-1)").unwrap_err();
        assert!(refused.starts_with("23514 "), "{refused}");
        let drawn = ok(&mut a, "INSERT INTO t (n) VALUES (1) RETURNING id");
        assert_eq!(drawn, ["2"], "under {level}");
        child.kill().unwrap();
        child.wait().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
