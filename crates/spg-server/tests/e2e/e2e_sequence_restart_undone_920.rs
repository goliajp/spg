//! 9.2.0 — `ALTER SEQUENCE ... RESTART` and `TRUNCATE ... RESTART IDENTITY` in a
//! part of a transaction block that is undone alone, by an EXCEPTION or by
//! ROLLBACK TO: the sequence goes on from the last number it gave out before
//! that part, whatever the block did to it. PostgreSQL 18.6's answers.

use std::cell::Cell;

use crate::e2e_drop_column_920::{across_restarts, reconnect, start};
use crate::e2e_exception_undoes_table_change_920::undone;
use crate::e2e_table_locks_920::{ok, unique_dir};

/// `before`, then in a part of the same DO that an EXCEPTION undoes `body`,
/// then `after`.
fn around(before: &str, body: &str, after: &str) -> String {
    format!(
        "DO $$ DECLARE v bigint; BEGIN {before}; BEGIN {body}; RAISE EXCEPTION 'x'; \
         EXCEPTION WHEN OTHERS THEN NULL; END; {after}; END $$"
    )
}

/// What is asked once the block has ended, and after each of two starts.
enum Then<'a> {
    /// A draw answers this number, the next one the number after it.
    Draws(&'a str, i64),
    Rows(&'a str, &'a [&'a str]),
}
use Then::{Draws, Rows};

/// `block` in a transaction, then a statement of it with its answer, and
/// how it ends.
struct Restarted<'a> {
    setup: &'a [&'a str],
    block: &'a [String],
    asked: (&'a str, &'a str),
    end: &'a str,
    then: Then<'a>,
}

fn restarted(scene: &Restarted) {
    let dir = unique_dir();
    let (child, mut a) = start(&dir);
    for sql in scene.setup {
        ok(&mut a, sql);
    }
    ok(&mut a, "BEGIN");
    for sql in scene.block {
        ok(&mut a, sql);
    }
    let (sql, answer) = scene.asked;
    assert_eq!(ok(&mut a, sql), [answer], "{:?}", scene.block);
    ok(&mut a, scene.end);
    drop(a);
    let drawn = Cell::new(0);
    let mut child = across_restarts(&dir, child, |s| match scene.then {
        Draws(sql, first) => {
            let next = first + drawn.replace(drawn.get() + 1);
            assert_eq!(ok(s, sql), [next.to_string()], "{:?}", scene.block);
        }
        Rows(sql, rows) => assert_eq!(ok(s, sql), rows, "{:?}", scene.block),
    });
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_restart_undone_of_a_sequence_renamed_or_moved_in_the_block() {
    let rename = "ALTER SEQUENCE sq RENAME TO s2".to_string();
    let setup = [
        "CREATE SEQUENCE sq",
        "SELECT setval('sq', 3)",
        "CREATE SCHEMA sa",
    ];
    let next = "SELECT nextval('s2')";
    restarted(&Restarted {
        setup: &setup,
        block: &[
            rename.clone(),
            around(
                "v := nextval('s2')",
                "ALTER SEQUENCE s2 RESTART WITH 1",
                "NULL",
            ),
        ],
        asked: (next, "5"),
        end: "COMMIT",
        then: Draws(next, 6),
    });
    let moved = "SELECT nextval('sa.sq')";
    restarted(&Restarted {
        setup: &setup,
        block: &[
            "ALTER SEQUENCE sq SET SCHEMA sa".to_string(),
            undone("ALTER SEQUENCE sa.sq RESTART WITH 1"),
        ],
        asked: (moved, "4"),
        end: "COMMIT",
        then: Draws(moved, 5),
    });
    // an outer restart that stays
    restarted(&Restarted {
        setup: &setup,
        block: &[
            rename.clone(),
            around(
                "ALTER SEQUENCE s2 RESTART WITH 20",
                "ALTER SEQUENCE s2 RESTART WITH 1",
                "NULL",
            ),
        ],
        asked: (next, "20"),
        end: "COMMIT",
        then: Draws(next, 21),
    });
    // `setval` is not taken back
    let sq = "SELECT nextval('sq')";
    restarted(&Restarted {
        setup: &setup,
        block: &[rename, undone("PERFORM setval('s2', 40)")],
        asked: (next, "41"),
        end: "ROLLBACK",
        then: Draws(sq, 42),
    });
}

#[test]
fn a_restart_undone_of_a_sequence_the_block_made() {
    let restart = |name: &str| {
        around(
            &format!("v := nextval('{name}')"),
            &format!("ALTER SEQUENCE {name} RESTART WITH 50; v := nextval('{name}')"),
            "NULL",
        )
    };
    let next = "SELECT nextval('d1')";
    let again = ["DROP SEQUENCE d1", "CREATE SEQUENCE d1 START 100"].map(String::from);
    for (end, then) in [("COMMIT", 102), ("ROLLBACK", 4)] {
        restarted(&Restarted {
            setup: &["CREATE SEQUENCE d1", "SELECT setval('d1', 3)"],
            block: &[again.as_slice(), &[restart("d1")]].concat(),
            asked: (next, "101"),
            end,
            then: Draws(next, then),
        });
    }
    let next = "SELECT nextval('n1')";
    for body in [
        restart("n1"),
        around(
            "v := nextval('n1')",
            "ALTER SEQUENCE n1 RESTART WITH 50",
            "NULL",
        ),
    ] {
        restarted(&Restarted {
            setup: &[],
            block: &["CREATE SEQUENCE n1".to_string(), body],
            asked: (next, "2"),
            end: "COMMIT",
            then: Draws(next, 3),
        });
    }
    // the definition goes back with the position
    restarted(&Restarted {
        setup: &[],
        block: &[
            "CREATE SEQUENCE n1".to_string(),
            around(
                "v := nextval('n1')",
                "ALTER SEQUENCE n1 INCREMENT 10 RESTART WITH 50",
                "v := nextval('n1')",
            ),
        ],
        asked: (next, "3"),
        end: "COMMIT",
        then: Draws(next, 4),
    });
    // the name was another sequence's when the statement began
    let swapped = "DO $$ DECLARE v bigint; BEGIN v := nextval('sq'); \
                   ALTER SEQUENCE sq RENAME TO s2; CREATE SEQUENCE sq START 100; \
                   BEGIN ALTER SEQUENCE sq RESTART WITH 50; RAISE EXCEPTION 'x'; \
                   EXCEPTION WHEN OTHERS THEN NULL; END; END $$";
    restarted(&Restarted {
        setup: &["CREATE SEQUENCE sq", "SELECT setval('sq', 3)"],
        block: &[swapped.to_string()],
        asked: ("SELECT nextval('sq'), nextval('s2')", "100|5"),
        end: "COMMIT",
        then: Draws("SELECT nextval('sq')", 101),
    });
    let nothing = "SELECT 1";
    restarted(&Restarted {
        setup: &[],
        block: &[
            "CREATE TABLE tj (id serial, v int)".to_string(),
            around(
                "INSERT INTO tj (v) VALUES (1)",
                "TRUNCATE tj RESTART IDENTITY",
                "INSERT INTO tj (v) VALUES (2)",
            ),
        ],
        asked: (nothing, "1"),
        end: "COMMIT",
        then: Rows("SELECT id, v FROM tj ORDER BY id", &["1|1", "2|2"]),
    });
}

#[test]
fn a_restart_undone_of_the_sequence_of_a_serial_renamed_in_the_block() {
    let rows = ["1|1", "2|2", "3|3", "4|9"];
    restarted(&Restarted {
        setup: &[
            "CREATE TABLE tj (id serial, v int)",
            "INSERT INTO tj (v) VALUES (1), (2), (3)",
        ],
        block: &[
            "ALTER SEQUENCE tj_id_seq RENAME TO tq".to_string(),
            undone("TRUNCATE tj RESTART IDENTITY"),
            "INSERT INTO tj (v) VALUES (9)".to_string(),
        ],
        asked: ("SELECT count(*) FROM tj", "4"),
        end: "COMMIT",
        then: Rows("SELECT id, v FROM tj ORDER BY id", &rows),
    });
}

#[test]
fn a_restart_undone_by_rollback_to() {
    let block = |sqls: &[&str]| sqls.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
    let next = "SELECT nextval('r1')";
    restarted(&Restarted {
        setup: &["CREATE SEQUENCE r1", "SELECT setval('r1', 3)"],
        block: &block(&[
            "SAVEPOINT a",
            "ALTER SEQUENCE r1 RESTART WITH 1",
            "ALTER SEQUENCE r1 RENAME TO r2",
            "SELECT nextval('r2')",
            "ROLLBACK TO a",
        ]),
        asked: (next, "4"),
        end: "COMMIT",
        then: Draws(next, 5),
    });
    // one the block made
    restarted(&Restarted {
        setup: &[],
        block: &block(&[
            "CREATE SEQUENCE r1",
            next,
            "SAVEPOINT a",
            "ALTER SEQUENCE r1 RESTART WITH 50",
            next,
            "ROLLBACK TO a",
        ]),
        asked: (next, "2"),
        end: "COMMIT",
        then: Draws(next, 3),
    });
}

/// Another session makes a sequence after the savepoint, so the block's own
/// gets another number until the ROLLBACK TO, and the restart is found.
#[test]
fn a_restart_undone_of_a_sequence_numbered_again() {
    for restart_first in [false, true] {
        let dir = unique_dir();
        let (mut child, mut a) = start(&dir);
        let next = "SELECT nextval('n1')";
        let restart = "ALTER SEQUENCE n1 RESTART WITH 50";
        ok(&mut a, "BEGIN");
        ok(&mut a, "CREATE SEQUENCE n1");
        assert_eq!(ok(&mut a, next), ["1"]);
        ok(&mut a, "SAVEPOINT a");
        if restart_first {
            ok(&mut a, restart);
        }
        for sql in ["CREATE SEQUENCE other", "SELECT setval('other', 7)"] {
            ok(&mut reconnect(&dir), sql);
        }
        if !restart_first {
            ok(&mut a, restart);
        }
        assert_eq!(ok(&mut a, next), ["50"]);
        ok(&mut a, "ROLLBACK TO a");
        assert_eq!(ok(&mut a, next), ["2"], "{restart_first}");
        ok(&mut a, "COMMIT");
        assert_eq!(ok(&mut a, next), ["3"], "{restart_first}");
        assert_eq!(ok(&mut a, "SELECT nextval('other')"), ["8"]);
        child.kill().unwrap();
        child.wait().unwrap();
    }
}
