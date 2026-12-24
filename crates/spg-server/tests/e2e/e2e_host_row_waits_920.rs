//! 9.2.0 — the statement a host asked for takes up the rows it had matched
//! before it waited, and those its own rules insert ahead of it, also when
//! it runs once for each row (its SET or WHERE calls a function that
//! writes) or behind a statement the engine adds to a MERGE. Expected
//! values are PostgreSQL 18.6's where a test does not say otherwise; see
//! `e2e_body_row_waits_920` for how a case runs.

use crate::e2e_body_row_waits_920::{Case, H250, H251, LOOK, everywhere, live};

/// The other transaction inserts row 2 while it holds row 250.
const LATE: &[&str] = &["INSERT INTO t$ VALUES (2, 0); UPDATE t$ SET b = b + 10 WHERE id = 250"];
const ONE: &str = "DELETE FROM t$ WHERE id <> 250";
const LOG: &str = "CREATE TABLE l$ (id int)";
const WRITES: &str = "CREATE FUNCTION w$f(i int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN \
                      INSERT INTO l$ VALUES (i); RETURN 1; END $$";

fn case(
    setup: &'static [&'static str],
    holds: &'static [&'static str],
    stmt: &'static str,
    want: &'static [&'static str],
) -> Case {
    Case {
        setup,
        holds,
        stmt,
        look: LOOK,
        want,
        ..Case::default()
    }
}

/// Live only: its text is what the log has, and a recovery runs that alone.
#[test]
fn a_statement_run_for_each_row_leaves_rows_committed_meanwhile() {
    const LEAVES: &[&str] = &[
        "CREATE TABLE pt$ (id int PRIMARY KEY, b int) PARTITION BY RANGE (id)",
        "CREATE TABLE pa$ PARTITION OF pt$ FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE pb$ PARTITION OF pt$ FOR VALUES FROM (10) TO (20)",
        "INSERT INTO pt$ VALUES (1, 0), (11, 0), (12, 0)",
        LOG,
        WRITES,
    ];
    let leaves = |holds, stmt, want| Case {
        look: "SELECT id, b FROM pt$ ORDER BY id",
        ..case(LEAVES, holds, stmt, want)
    };
    live(&[
        case(
            &[ONE, LOG, WRITES],
            LATE,
            "UPDATE t$ SET b = b + w$f(id)",
            &["2|0", "250|11"],
        ),
        case(
            &[ONE, LOG, WRITES],
            LATE,
            "UPDATE t$ SET b = b + 1 WHERE w$f(id) = 1 RETURNING id",
            &["2|0", "250|11"],
        ),
        case(
            &[ONE, LOG, WRITES],
            LATE,
            "DELETE FROM t$ WHERE w$f(id) = 1",
            &["2|0"],
        ),
        case(
            &[LOG, WRITES],
            LATE,
            "UPDATE t$ SET b = b + w$f(id)",
            &["1|1", "2|0", "250|11", "251|1"],
        ),
        // the function is what waits
        case(
            &[
                "CREATE TABLE o$ (b int)",
                "INSERT INTO o$ VALUES (0)",
                "CREATE FUNCTION w$f(i int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN \
                 UPDATE o$ SET b = b + 1; RETURN 1; END $$",
            ],
            &["INSERT INTO t$ VALUES (2, 0); UPDATE o$ SET b = 10"],
            "UPDATE t$ SET b = b + w$f(id)",
            &["1|1", "2|0", "250|1", "251|1"],
        ),
        leaves(
            &["INSERT INTO pb$ VALUES (13, 0); UPDATE pb$ SET b = b + 10 WHERE id = 11"],
            "UPDATE pt$ SET b = b + w$f(id)",
            &["1|1", "11|11", "12|1", "13|0"],
        ),
        // a leaf the first run matched no row in
        leaves(
            &["INSERT INTO pa$ VALUES (3, 0); UPDATE pb$ SET b = b + 10 WHERE id = 11"],
            "UPDATE pt$ SET b = b + w$f(id) WHERE id > 2",
            &["1|0", "3|0", "11|11", "12|1"],
        ),
        // the parent alone: the function runs for no row of the child
        Case {
            look: "SELECT id, b FROM pt$ UNION SELECT id + 1000, 0 FROM l$ ORDER BY 1",
            ..case(
                &[
                    "CREATE TABLE pt$ (id int, b int)",
                    "CREATE TABLE pc$ () INHERITS (pt$)",
                    "INSERT INTO pt$ VALUES (1, 0)",
                    "INSERT INTO pc$ VALUES (11, 0), (12, 0)",
                    LOG,
                    WRITES,
                ],
                &["INSERT INTO pt$ VALUES (3, 0); UPDATE pt$ SET b = 10 WHERE id = 1"],
                "UPDATE ONLY pt$ SET b = b + w$f(id)",
                &["1|11", "3|0", "11|0", "12|0", "1001|0"],
            )
        },
    ]);
}

#[test]
fn a_statement_run_for_each_row_writes_every_row_it_matched() {
    everywhere(&[
        case(
            &[LOG, WRITES],
            &[H250, H251],
            "UPDATE t$ SET b = b + w$f(id)",
            &["1|1", "250|11", "251|11"],
        ),
        case(
            &[LOG, WRITES],
            &[H250],
            "DELETE FROM t$ WHERE w$f(id) = 1 AND id < 251",
            &["251|0"],
        ),
    ]);
}

const HELD: &[&str] = &["SELECT id FROM t$ WHERE id = 250 FOR UPDATE"];
const UPDATE: &str = "UPDATE t$ SET b = b + 1";
const BEFORE_UPDATE: &str = "CREATE FUNCTION s$f() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
     INSERT INTO t$ VALUES (5, 0); RETURN null; END $$; \
     CREATE TRIGGER s$ BEFORE UPDATE ON t$ FOR EACH STATEMENT EXECUTE FUNCTION s$f()";

#[test]
fn a_statement_that_waited_takes_the_rows_its_rules_insert() {
    const RULE: &str =
        "CREATE RULE r$ AS ON UPDATE TO t$ DO ALSO INSERT INTO t$ VALUES (old.id + 1000, 0)";
    const ALL: &[&str] = &["1|1", "250|1", "251|1", "1001|1", "1250|1", "1251|1"];
    everywhere(&[
        case(&[RULE], HELD, UPDATE, ALL),
        Case {
            in_block: true,
            ..case(&[RULE], HELD, UPDATE, ALL)
        },
        case(
            &["CREATE RULE r$ AS ON DELETE TO t$ DO ALSO INSERT INTO t$ VALUES (old.id + 1000, 0)"],
            HELD,
            "DELETE FROM t$",
            &[],
        ),
        case(
            &[
                "CREATE VIEW v$ AS SELECT id, b FROM t$",
                "CREATE RULE r$ AS ON UPDATE TO v$ DO ALSO INSERT INTO t$ VALUES (old.id + 1000, 0)",
            ],
            HELD,
            "UPDATE v$ SET b = b + 1",
            ALL,
        ),
    ]);
}

/// Live only, as above.
#[test]
fn a_statement_with_rules_leaves_the_other_rows_new_after_its_wait() {
    const HELD_LATE: &[&str] =
        &["INSERT INTO t$ VALUES (2, 0); SELECT id FROM t$ WHERE id = 250 FOR UPDATE"];
    live(&[
        case(
            &["CREATE RULE r$ AS ON UPDATE TO t$ WHERE old.id = 250 \
                 DO ALSO INSERT INTO t$ VALUES (old.id + 1000, 0)"],
            HELD_LATE,
            UPDATE,
            &["1|1", "2|0", "250|1", "251|1", "1250|1"],
        ),
        // the rule's own update, run again, finds row 2 and changes it: it
        // is still none of the statement's. PostgreSQL's finds none, and
        // leaves 2|0.
        case(
            &["CREATE RULE r$ AS ON DELETE TO t$ WHERE old.id = 1 \
                 DO ALSO UPDATE t$ SET b = b + 100 WHERE id = 2"],
            HELD_LATE,
            "DELETE FROM t$",
            &["2|100"],
        ),
        case(
            &[
                "CREATE RULE r$ AS ON UPDATE TO t$ WHERE old.id = 250 \
                 DO ALSO INSERT INTO t$ VALUES (old.id + 1000, 0)",
                BEFORE_UPDATE,
            ],
            HELD,
            UPDATE,
            &["1|1", "5|0", "250|1", "251|1", "1250|1"],
        ),
        // a rule's row in the next leaf, and one a trigger of the first
        // leaf inserts there after it
        Case {
            look: "SELECT id, b FROM pt$ ORDER BY id",
            ..case(
                &[
                    "CREATE TABLE pt$ (id int PRIMARY KEY, b int) PARTITION BY RANGE (id)",
                    "CREATE TABLE pa$ PARTITION OF pt$ FOR VALUES FROM (0) TO (10)",
                    "CREATE TABLE pb$ PARTITION OF pt$ FOR VALUES FROM (10) TO (20)",
                    "INSERT INTO pt$ VALUES (1, 0), (11, 0), (12, 0)",
                    "CREATE RULE r$ AS ON UPDATE TO pt$ WHERE old.id = 1 \
                     DO ALSO INSERT INTO pt$ VALUES (14, 0)",
                    "CREATE FUNCTION a$f() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
                     IF new.id = 1 THEN INSERT INTO pb$ VALUES (16, 0); END IF; \
                     RETURN null; END $$",
                    "CREATE TRIGGER a$ AFTER UPDATE ON pa$ FOR EACH ROW EXECUTE FUNCTION a$f()",
                ],
                &["INSERT INTO pb$ VALUES (13, 0); UPDATE pb$ SET b = b + 10 WHERE id = 11"],
                "UPDATE pt$ SET b = b + 1",
                &["1|1", "11|11", "12|1", "13|0", "14|1", "16|0"],
            )
        },
    ]);
}

/// The MERGE, run first as the statement reads its result, moves its row
/// only once the other transaction has committed, with a DELETE of the
/// engine's own from the leaf the statement updates.
/// (PostgreSQL's MERGE, not run again, moves none; what the statement does
/// to the leaf is as PostgreSQL's.)
#[test]
fn a_row_a_merge_moves_takes_no_turn_of_the_statements() {
    const LEAVES: &[&str] = &[
        "CREATE TABLE pt$ (id int PRIMARY KEY, b int) PARTITION BY RANGE (id)",
        "CREATE TABLE pa$ PARTITION OF pt$ FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE pb$ PARTITION OF pt$ FOR VALUES FROM (10) TO (20)",
        "INSERT INTO pt$ VALUES (1, 0), (2, 0)",
        "CREATE TABLE d$ (id int, dest int)",
        "INSERT INTO d$ VALUES (1, 1)",
    ];
    let merge = |holds, want| Case {
        look: "SELECT id, b FROM pa$ UNION ALL SELECT id + 100, b FROM pb$ ORDER BY 1",
        ..case(
            LEAVES,
            holds,
            "WITH m AS (MERGE INTO pt$ USING d$ ON pt$.id = d$.id \
             WHEN MATCHED THEN UPDATE SET id = d$.dest RETURNING pt$.id) \
             UPDATE pa$ SET b = b + 1 WHERE id BETWEEN 2 AND (SELECT count(*) + 8 FROM m)",
            want,
        )
    };
    everywhere(&[merge(
        &["UPDATE d$ SET dest = 15; UPDATE pa$ SET b = b + 10 WHERE id = 2"],
        &["2|11", "115|0"],
    )]);
    live(&[merge(
        &["UPDATE d$ SET dest = 15; INSERT INTO pa$ VALUES (3, 0); \
           UPDATE pa$ SET b = b + 10 WHERE id = 2"],
        &["2|11", "3|0", "115|0"],
    )]);
}
