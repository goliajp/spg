//! 9.2.0 — the statements a trigger, a rule, an EXECUTE or a WITH query
//! runs keep every row they write when one of them waits: a plain UPDATE of
//! row 250, held by another transaction, whose AFTER trigger updates row 1
//! of the same table left row 1 at 1 where PostgreSQL 18.6 ends at 2 (the
//! trigger fires for row 1 too), and `WITH x AS (UPDATE t … WHERE id = 250)
//! UPDATE t … WHERE id = 1` answered `UPDATE 0`. Expected values are
//! PostgreSQL 18.6's where a test does not say otherwise; see
//! `e2e_body_row_waits_920` for how a case runs.

use crate::e2e_body_row_waits_920::{Case, H250, H251, LOOK, everywhere, live};

/// A row trigger `$when` on `$table` that runs `$body`.
macro_rules! trigger {
    ($name:literal, $on:literal, $body:literal) => {
        concat!(
            "CREATE FUNCTION ",
            $name,
            "f() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN ",
            $body,
            " RETURN new; END $$; CREATE TRIGGER ",
            $name,
            " ",
            $on,
            " FOR EACH ROW EXECUTE FUNCTION ",
            $name,
            "f()"
        )
    };
}

fn one(setup: &'static [&'static str], stmt: &'static str, want: &'static [&'static str]) -> Case {
    Case {
        setup,
        holds: &[H250],
        stmt,
        look: LOOK,
        want,
        ..Case::default()
    }
}

fn two(setup: &'static [&'static str], stmt: &'static str, want: &'static [&'static str]) -> Case {
    Case {
        holds: &[H250, H251],
        ..one(setup, stmt, want)
    }
}

const BESIDE: &str = "CREATE TABLE o$ (id int PRIMARY KEY, b int)";
const BESIDE_ROW: &str = "INSERT INTO o$ VALUES (1, 0)";

#[test]
fn a_trigger_keeps_the_rows_it_wrote_before_the_wait() {
    everywhere(&[
        // the holder's update fires it too
        one(
            &[trigger!(
                "tr$",
                "AFTER UPDATE ON t$",
                "IF new.id = 250 THEN UPDATE t$ SET b = b + 1 WHERE id = 1; END IF;"
            )],
            "UPDATE t$ SET b = b + 1 WHERE id = 250",
            &["1|2", "250|11", "251|0"],
        ),
        // the trigger's own update fires it again, and does not wait
        one(
            &[
                BESIDE,
                BESIDE_ROW,
                "CREATE TABLE p$ (id int PRIMARY KEY, b int)",
                "INSERT INTO p$ VALUES (1, 0)",
                trigger!(
                    "tr$",
                    "AFTER UPDATE ON o$",
                    "UPDATE t$ SET b = b + 1 WHERE id = 1; UPDATE p$ SET b = b + 1 WHERE id = 1; \
                     UPDATE t$ SET b = b + 1 WHERE id = 251;"
                ),
                trigger!(
                    "tp$",
                    "AFTER UPDATE ON p$",
                    "UPDATE t$ SET b = b + 1 WHERE id = 1; UPDATE t$ SET b = b + 1 WHERE id = 250;"
                ),
            ],
            "UPDATE o$ SET b = 1",
            &["1|2", "250|11", "251|1"],
        ),
        one(
            &[
                "CREATE FUNCTION s$f() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
                 IF pg_trigger_depth() = 1 THEN UPDATE t$ SET b = b + 1 WHERE id = 1; END IF; \
                 RETURN null; END $$",
                "CREATE TRIGGER s$ BEFORE UPDATE ON t$ FOR EACH STATEMENT EXECUTE FUNCTION s$f()",
            ],
            "UPDATE t$ SET b = b + 1 WHERE id = 250",
            &["1|2", "250|11", "251|0"],
        ),
        Case {
            look: "SELECT id, b FROM t$ UNION ALL SELECT id + 1000, b FROM l$ ORDER BY 1, 2",
            ..one(
                &[
                    "CREATE TABLE l$ (id int, b int)",
                    trigger!(
                        "tr$",
                        "AFTER UPDATE ON t$",
                        "INSERT INTO l$ VALUES (new.id, new.b);"
                    ),
                ],
                "UPDATE t$ SET b = b + 1 WHERE id IN (1, 250)",
                &["1|1", "250|11", "251|0", "1001|1", "1250|10", "1250|11"],
            )
        },
    ]);
}

#[test]
fn a_with_query_and_its_statement_each_keep_their_rows() {
    everywhere(&[
        one(
            &[],
            "WITH x AS (UPDATE t$ SET b = b + 1 WHERE id = 1 RETURNING id) \
             UPDATE t$ SET b = b + 1 WHERE id = 250",
            &["1|1", "250|11", "251|0"],
        ),
        one(
            &[],
            "WITH x AS (UPDATE t$ SET b = b + 1 WHERE id = 250 RETURNING id) \
             UPDATE t$ SET b = b + 1 WHERE id = 1",
            &["1|1", "250|11", "251|0"],
        ),
        one(
            &[],
            "WITH x AS (UPDATE t$ SET b = b + 1 WHERE id = 250 RETURNING id) \
             DELETE FROM t$ WHERE id = 1",
            &["250|11", "251|0"],
        ),
        two(
            &[],
            "WITH x AS (UPDATE t$ SET b = b + 1 WHERE id = 250 RETURNING id) \
             UPDATE t$ SET b = b + 1 WHERE id = 251",
            &["1|0", "250|11", "251|11"],
        ),
    ]);
}

#[test]
fn rules_executes_and_locking_reads_keep_their_rows() {
    everywhere(&[
        one(
            &[
                BESIDE,
                BESIDE_ROW,
                "CREATE RULE r$ AS ON UPDATE TO o$ DO ALSO (UPDATE t$ SET b = b + 1 WHERE id = 1; \
                 UPDATE t$ SET b = b + 1 WHERE id = 250)",
            ],
            "UPDATE o$ SET b = 1",
            &["1|1", "250|11", "251|0"],
        ),
        two(
            &[
                BESIDE,
                BESIDE_ROW,
                "CREATE RULE r$ AS ON UPDATE TO o$ DO INSTEAD (\
                 UPDATE t$ SET b = b + 1 WHERE id = 250; UPDATE t$ SET b = b + 1 WHERE id = 251)",
            ],
            "UPDATE o$ SET b = 1",
            &["1|0", "250|11", "251|11"],
        ),
        Case {
            session: &["PREPARE q$(int) AS UPDATE t$ SET b = b + 1 WHERE id = %1"],
            ..two(
                &[],
                "DO $$ BEGIN EXECUTE 'EXECUTE q$(1)'; EXECUTE 'EXECUTE q$(250)'; \
                 EXECUTE 'EXECUTE q$(251)'; UPDATE t$ SET b = b + 1 WHERE id = 1; END $$",
                &["1|2", "250|11", "251|11"],
            )
        },
        one(
            &[],
            "DO $$ DECLARE v int; BEGIN UPDATE t$ SET b = b + 1 WHERE id = 1; \
             SELECT b INTO v FROM t$ WHERE id = 250 FOR UPDATE; \
             UPDATE t$ SET b = v + 100 WHERE id = 251; UPDATE t$ SET b = v + 1 WHERE id = 250; \
             END $$",
            &["1|1", "250|11", "251|110"],
        ),
    ]);
}

/// A holder that also inserts a row while the statement waits for it.
fn beside(
    setup: &'static [&'static str],
    stmt: &'static str,
    want: &'static [&'static str],
) -> Case {
    Case {
        holds: &["INSERT INTO t$ VALUES (2, 0); UPDATE t$ SET b = b + 10 WHERE id = 250"],
        ..one(setup, stmt, want)
    }
}

/// A body's statement that waited runs again as it is, so it also takes the
/// row committed meanwhile, live as at recovery. PostgreSQL's goes on where
/// it waited and leaves row 2 alone.
#[test]
fn a_bodys_statement_that_waited_takes_rows_committed_meanwhile() {
    const ALL: &[&str] = &["1|1", "2|1", "250|11", "251|1"];
    everywhere(&[
        beside(&[], "DO $$ BEGIN UPDATE t$ SET b = b + 1; END $$", ALL),
        beside(&[], "DO $$ BEGIN DELETE FROM t$ WHERE b < 50; END $$", &[]),
        beside(
            &[],
            "DO $$ DECLARE r record; BEGIN FOR r IN SELECT id FROM t$ ORDER BY id FOR UPDATE LOOP \
             UPDATE t$ SET b = b + 1 WHERE id = r.id; END LOOP; END $$",
            ALL,
        ),
        beside(
            &[],
            "DO $$ DECLARE v int; BEGIN v := (SELECT id FROM t$ WHERE id > 1 ORDER BY id LIMIT 1 \
             FOR UPDATE); UPDATE t$ SET b = b + 1 WHERE id = v; END $$",
            &["1|0", "2|1", "250|10", "251|0"],
        ),
        beside(
            &[
                BESIDE,
                BESIDE_ROW,
                trigger!("tr$", "AFTER UPDATE ON o$", "UPDATE t$ SET b = b + 1;"),
            ],
            "UPDATE o$ SET b = 1",
            ALL,
        ),
        beside(
            &[
                "CREATE PROCEDURE p$() LANGUAGE sql AS $$ UPDATE t$ SET b = b + 1 WHERE id = 1; \
                 UPDATE t$ SET b = b + 1 $$",
            ],
            "CALL p$()",
            &["1|2", "2|1", "250|11", "251|1"],
        ),
    ]);
}

/// A statement trigger BEFORE UPDATE of the case's table that runs `$body`,
/// not again for an UPDATE of its own.
macro_rules! before_update {
    ($body:literal) => {
        concat!(
            "CREATE FUNCTION s$f() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN ",
            "IF pg_trigger_depth() = 1 THEN ",
            $body,
            " END IF; RETURN null; END $$; ",
            "CREATE TRIGGER s$ BEFORE UPDATE ON t$ FOR EACH STATEMENT EXECUTE FUNCTION s$f()"
        )
    };
}

/// The host's own statement still takes up only the rows it had matched,
/// whatever ran beside it: a trigger, a rule, a WITH query, another leaf.
/// Live only: its text is what the log has, and a recovery runs that alone.
#[test]
fn a_hosts_statement_that_waited_leaves_rows_committed_meanwhile() {
    const ALL: &[&str] = &["1|1", "2|0", "250|11", "251|1"];
    const UPDATE: &str = "UPDATE t$ SET b = b + 1";
    const LOG: &str = "CREATE TABLE l$ (id int, b int)";
    // fires no trigger of the table itself
    const LOCKS: &str = "INSERT INTO t$ VALUES (2, 0); SELECT id FROM t$ WHERE id = 250 FOR UPDATE";
    const O_LOGS: &[&str] = &[
        BESIDE,
        BESIDE_ROW,
        LOG,
        trigger!(
            "tr$",
            "AFTER UPDATE ON o$",
            "INSERT INTO l$ VALUES (new.id, new.b);"
        ),
    ];
    const LEAVES: &[&str] = &[
        "CREATE TABLE pt$ (id int PRIMARY KEY, b int) PARTITION BY RANGE (id)",
        "CREATE TABLE pa$ PARTITION OF pt$ FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE pb$ PARTITION OF pt$ FOR VALUES FROM (10) TO (20)",
        "INSERT INTO pt$ VALUES (1, 0), (11, 0), (12, 0)",
        trigger!(
            "tr$",
            "AFTER UPDATE ON pa$",
            "UPDATE pb$ SET b = b + 100 WHERE id = 12;"
        ),
    ];
    live(&[
        beside(&[], UPDATE, ALL),
        beside(
            &[LOG, before_update!("INSERT INTO l$ VALUES (7, 7);")],
            UPDATE,
            ALL,
        ),
        // an EXECUTE inside the trigger ends nothing of the host's
        Case {
            session: &["PREPARE q$ AS INSERT INTO l$ VALUES (7, 7)"],
            holds: &["PREPARE q$ AS SELECT 1; INSERT INTO t$ VALUES (2, 0); \
                 UPDATE t$ SET b = b + 10 WHERE id = 250"],
            ..beside(&[LOG, before_update!("EXECUTE 'EXECUTE q$';")], UPDATE, ALL)
        },
        // nor does it make the host's next query its first again
        Case {
            session: &["PREPARE q$ AS SELECT 1"],
            holds: &["PREPARE q$ AS SELECT 1; UPDATE t$ SET b = b + 10 WHERE id = 250"],
            ..beside(
                &[trigger!(
                    "tr$",
                    "AFTER UPDATE ON t$",
                    "EXECUTE 'EXECUTE q$';"
                )],
                "WITH x AS (UPDATE t$ SET b = b + 1 WHERE id = 250 RETURNING id) \
                 DELETE FROM t$ WHERE id < (SELECT count(*) FROM x) * 200",
                &["250|11", "251|0"],
            )
        },
        beside(
            &[
                LOG,
                "CREATE RULE r$ AS ON UPDATE TO t$ DO ALSO INSERT INTO l$ VALUES (8, 8)",
            ],
            UPDATE,
            ALL,
        ),
        beside(
            &[
                LOG,
                "CREATE RULE r$ AS ON DELETE TO t$ DO ALSO INSERT INTO l$ VALUES (8, 8)",
            ],
            "DELETE FROM t$ WHERE b < 50",
            &["2|0"],
        ),
        beside(
            O_LOGS,
            "WITH x AS (UPDATE o$ SET b = 1 RETURNING id) UPDATE t$ SET b = b + 1 \
             WHERE id > (SELECT count(*) FROM x) - 100",
            ALL,
        ),
        beside(
            O_LOGS,
            "WITH x AS (UPDATE o$ SET b = 1 RETURNING id), \
             y AS (UPDATE t$ SET b = b + 1 RETURNING id) \
             SELECT (SELECT count(*) FROM x), (SELECT count(*) FROM y)",
            ALL,
        ),
        beside(
            &[
                "CREATE TABLE l$ (id int)",
                "CREATE FUNCTION w$f(i int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN \
                 INSERT INTO l$ VALUES (i); RETURN 1; END $$",
            ],
            "UPDATE t$ SET b = b + 1 WHERE id IN (SELECT id FROM t$) RETURNING w$f(id)",
            ALL,
        ),
        // what a trigger wrote ahead of the statement stays written
        Case {
            holds: &[LOCKS],
            ..beside(
                &[before_update!("UPDATE t$ SET b = b + 100 WHERE id = 1;")],
                "UPDATE t$ SET b = b + 1 WHERE id > 1",
                &["1|100", "2|0", "250|1", "251|1"],
            )
        },
        Case {
            holds: &[LOCKS],
            ..beside(
                &[before_update!("INSERT INTO t$ VALUES (5, 0);")],
                UPDATE,
                &["1|1", "2|0", "5|0", "250|1", "251|1"],
            )
        },
        // a row one leaf's trigger changed is still one the next leaf matched
        Case {
            holds: &["INSERT INTO pb$ VALUES (13, 0); UPDATE pb$ SET b = b + 10 WHERE id = 11"],
            look: "SELECT id, b FROM pt$ ORDER BY id",
            ..one(
                LEAVES,
                "UPDATE pt$ SET b = b + 1",
                &["1|1", "11|11", "12|101", "13|0"],
            )
        },
        // a second wait leaves the first one's rows known, and there
        Case {
            vacuum: true,
            holds: &[
                "INSERT INTO t$ VALUES (2, 0); UPDATE t$ SET b = b + 10 WHERE id = 250",
                "UPDATE o$ SET b = 10",
            ],
            ..beside(
                &[BESIDE, BESIDE_ROW],
                "WITH x AS (UPDATE t$ SET b = b + 1 RETURNING id) \
                 UPDATE o$ SET b = b + 1 WHERE id <= (SELECT count(*) FROM x)",
                ALL,
            )
        },
    ]);
}

/// A body reads anew after the wait, so what the other transaction committed
/// may send it another way than its first run went (PostgreSQL's goes on
/// where it waited). What it then writes is written, live as at recovery.
#[test]
fn a_body_that_goes_another_way_after_the_wait_writes_all_of_it() {
    const WAY: &[&str] = &[
        "CREATE TABLE w$ (id int)",
        "CREATE TABLE o$ (n int PRIMARY KEY, id int)",
        "INSERT INTO o$ VALUES (1, 1)",
    ];
    let way = |holds, stmt, want| Case {
        holds,
        ..one(WAY, stmt, want)
    };
    everywhere(&[
        // the same statements, with another row in w$
        way(
            &["UPDATE o$ SET id = 251; UPDATE t$ SET b = b + 10 WHERE id > 1"],
            "DO $$ BEGIN INSERT INTO w$ SELECT id FROM o$; \
             UPDATE t$ SET b = b + 1 WHERE id = 250 OR id IN (SELECT id FROM w$); END $$",
            &["1|0", "250|11", "251|11"],
        ),
        // the first run deleted row 1, this one does not
        way(
            &["UPDATE o$ SET id = 77; UPDATE t$ SET b = b + 10 WHERE id = 250"],
            "DO $$ BEGIN DELETE FROM t$ WHERE id IN (SELECT id FROM o$); \
             UPDATE t$ SET b = b + 1; END $$",
            &["1|1", "250|11", "251|1"],
        ),
        // another update in the place of the one that waited
        way(
            &["UPDATE o$ SET id = 2; UPDATE t$ SET b = b + 10 WHERE id > 1"],
            "DO $$ DECLARE v int := 250; BEGIN SELECT 249 + id INTO v FROM o$; \
             UPDATE t$ SET b = b + 1 WHERE id = v; END $$",
            &["1|0", "250|10", "251|11"],
        ),
    ]);
}
