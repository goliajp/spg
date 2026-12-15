//! 9.2.0 — an AUTO_INCREMENT value a MySQL trigger gives a row is the
//! row's, in INSERT, INSERT IGNORE, REPLACE and ON DUPLICATE KEY UPDATE
//! alike; one it leaves or makes 0 or NULL is generated, numbering on from
//! the rows before. SPG wrote the generated value over the trigger's in the
//! last three. `LAST_INSERT_ID()` is the first value generated, and the id
//! the statement answers with that one, or with none the last written.
//! Expected answers are MySQL 9.7.4's.

use spg_engine::{Engine, QueryResult};

fn mysql(setup: &[&str]) -> Engine {
    let mut e = Engine::new().with_clock(|| 1_797_264_903_120_000);
    e.set_mysql_wire_session();
    e.execute("CREATE TABLE p (id int primary key auto_increment, v int)")
        .unwrap();
    for sql in setup {
        e.execute(sql).unwrap();
    }
    e
}

fn text(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap() {
        QueryResult::Rows { rows, .. } => spg_engine::eval::value_to_text(&rows[0].values[0]),
        other => panic!("{other:?}"),
    }
}

/// Runs `sql`; the id it answers with, `LAST_INSERT_ID()`, and the rows as `id:v`.
fn after(e: &mut Engine, sql: &str) -> (u64, String, String) {
    e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    let id = e.statement_insert_id();
    let last = text(e, "SELECT last_insert_id()");
    let rows = text(
        e,
        "SELECT group_concat(id, ':', ifnull(v, 'n') ORDER BY id) FROM p",
    );
    (id, last, rows)
}

fn check(e: &mut Engine, steps: &[(&str, u64, &str, &str)]) {
    for (sql, id, last, rows) in steps {
        let want = (*id, String::from(*last), String::from(*rows));
        assert_eq!(after(e, sql), want, "{sql}");
    }
}

#[test]
fn a_value_the_trigger_gives_is_the_rows() {
    let mut e = mysql(&["CREATE TRIGGER g BEFORE INSERT ON p FOR EACH ROW SET NEW.id = 100"]);
    check(
        &mut e,
        &[
            ("INSERT IGNORE INTO p (v) VALUES (1)", 100, "0", "100:1"),
            ("REPLACE INTO p (v) VALUES (2)", 100, "0", "100:2"),
            (
                "INSERT INTO p (v) VALUES (3) ON DUPLICATE KEY UPDATE v = v + 40",
                100,
                "0",
                "100:42",
            ),
            ("INSERT IGNORE INTO p (v) VALUES (4)", 0, "0", "100:42"),
        ],
    );
}

#[test]
fn the_rows_it_leaves_alone_number_on() {
    let mut e = mysql(&["CREATE TRIGGER g BEFORE INSERT ON p FOR EACH ROW \
                         SET NEW.id = if(NEW.v > 10, NEW.v, NEW.id)"]);
    check(
        &mut e,
        &[
            (
                "INSERT INTO p (v) VALUES (1), (20), (2), (3)",
                1,
                "1",
                "1:1,20:20,21:2,22:3",
            ),
            (
                "INSERT IGNORE INTO p (v) VALUES (30), (4), (20), (5)",
                31,
                "31",
                "1:1,20:20,21:2,22:3,30:30,31:4,32:5",
            ),
            (
                "REPLACE INTO p (v) VALUES (40), (20), (6)",
                41,
                "41",
                "1:1,20:20,21:2,22:3,30:30,31:4,32:5,40:40,41:6",
            ),
            (
                "INSERT INTO p (v) VALUES (50), (20), (7) ON DUPLICATE KEY UPDATE v = -1",
                51,
                "51",
                "1:1,20:-1,21:2,22:3,30:30,31:4,32:5,40:40,41:6,50:50,51:7",
            ),
            (
                "INSERT INTO p (v) VALUES (60), (70)",
                70,
                "51",
                "1:1,20:-1,21:2,22:3,30:30,31:4,32:5,40:40,41:6,50:50,51:7,60:60,70:70",
            ),
        ],
    );
}

#[test]
fn the_trigger_supplied_id_leaves_the_counter_reservation_unused() {
    let mut e = mysql(&[
        "INSERT INTO p VALUES (150, 0)",
        "CREATE TRIGGER g BEFORE INSERT ON p FOR EACH ROW SET NEW.id = 100",
        "INSERT INTO p (v) VALUES (1)",
        "DROP TRIGGER g",
    ]);
    assert_eq!(
        after(&mut e, "INSERT INTO p (v) VALUES (2)"),
        (151, String::from("151"), String::from("100:1,150:0,151:2"))
    );
}

#[test]
fn the_upsert_reports_the_existing_id_instead_of_the_proposed_id() {
    let mut e = mysql(&[
        "ALTER TABLE p ADD UNIQUE (v)",
        "INSERT INTO p VALUES (101, 1)",
        "CREATE TRIGGER g BEFORE INSERT ON p FOR EACH ROW SET NEW.id = 100 + NEW.v + 2",
    ]);
    assert_eq!(
        after(
            &mut e,
            "INSERT INTO p (v) VALUES (1) ON DUPLICATE KEY UPDATE v = 30"
        ),
        (101, String::from("0"), String::from("101:30"))
    );
}

#[test]
fn a_value_it_makes_zero_or_null_is_generated() {
    let mut e = mysql(&["CREATE TRIGGER g BEFORE INSERT ON p FOR EACH ROW SET NEW.id = 0"]);
    check(
        &mut e,
        &[
            ("INSERT INTO p (v) VALUES (1), (2)", 1, "1", "1:1,2:2"),
            (
                "INSERT INTO p (id, v) VALUES (50, 3)",
                3,
                "3",
                "1:1,2:2,3:3",
            ),
        ],
    );
    let mut e = mysql(&["CREATE TRIGGER g BEFORE INSERT ON p FOR EACH ROW SET NEW.id = NULL"]);
    check(
        &mut e,
        &[
            ("INSERT INTO p (v) VALUES (4)", 1, "1", "1:4"),
            ("INSERT INTO p (id, v) VALUES (90, 5)", 2, "2", "1:4,2:5"),
            (
                "INSERT IGNORE INTO p (id, v) VALUES (91, 6)",
                3,
                "3",
                "1:4,2:5,3:6",
            ),
        ],
    );
    // under NO_AUTO_VALUE_ON_ZERO a 0 is generated only for a value left out
    let mut e = mysql(&[
        "SET sql_mode = 'NO_AUTO_VALUE_ON_ZERO'",
        "CREATE TRIGGER g BEFORE INSERT ON p FOR EACH ROW SET NEW.v = NEW.id",
    ]);
    check(
        &mut e,
        &[
            ("INSERT INTO p (id) VALUES (0)", 0, "0", "0:0"),
            ("INSERT INTO p (id) VALUES (NULL)", 1, "1", "0:0,1:0"),
            ("INSERT INTO p () VALUES ()", 2, "2", "0:0,1:0,2:0"),
        ],
    );
}

#[test]
fn a_trigger_reads_the_rows_before_numbered() {
    let mut e = mysql(&[
        "CREATE TABLE s (id int primary key auto_increment, seen int, lid int)",
        "CREATE TRIGGER g BEFORE INSERT ON s FOR EACH ROW \
         SET NEW.seen = (SELECT max(id) FROM s), NEW.lid = last_insert_id()",
        "SET @x = last_insert_id(5)",
        "INSERT INTO s () VALUES (), (), ()",
        "INSERT INTO s (id) VALUES (50), (NULL)",
    ]);
    assert_eq!(
        text(
            &mut e,
            "SELECT group_concat(id, ':', ifnull(seen, 'n'), ':', lid ORDER BY id) FROM s"
        ),
        "1:n:5,2:1:5,3:2:5,50:3:1,51:50:1"
    );
}

#[test]
fn a_row_a_postgresql_trigger_drops_leaves_the_others_their_values() {
    let mut e = mysql(&["CREATE TRIGGER g BEFORE INSERT ON p FOR EACH ROW SET NEW.v = NEW.v + 1"]);
    e.set_mysql_dialect(false);
    for sql in [
        "CREATE FUNCTION skip() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN IF NEW.v = 2 THEN RETURN NULL; END IF; RETURN NEW; END $$",
        "CREATE TRIGGER z BEFORE INSERT ON p FOR EACH ROW EXECUTE FUNCTION skip()",
    ] {
        e.execute(sql).unwrap();
    }
    e.set_mysql_dialect(true);
    check(
        &mut e,
        &[(
            "INSERT IGNORE INTO p (id, v) VALUES (NULL, 1), (50, 2), (NULL, 3)",
            51,
            "51",
            "50:3,51:4",
        )],
    );
}

#[test]
fn past_the_last_value_the_last_is_there_already() {
    let mut e = mysql(&["CREATE TRIGGER g BEFORE INSERT ON p FOR EACH ROW \
                         SET NEW.id = if(NEW.v = 1, 2147483647, NEW.id)"]);
    let taken = e.execute("INSERT INTO p (v) VALUES (1), (2)").unwrap_err();
    assert!(taken.to_string().contains("2147483647"), "{taken}");
    let mut e = mysql(&["CREATE TRIGGER g BEFORE INSERT ON p FOR EACH ROW \
                         SET NEW.id = if(NEW.v = 1, 2147483647, NEW.id)"]);
    check(
        &mut e,
        &[(
            "INSERT IGNORE INTO p (v) VALUES (1), (2)",
            2_147_483_647,
            "0",
            "2147483647:1",
        )],
    );
    // no trigger: the second row of an IGNORE panicked the server
    let mut e = mysql(&[]);
    let taken = (e.execute("INSERT INTO p (id, v) VALUES (2147483647, 1), (NULL, 2)")).unwrap_err();
    assert!(
        taken.to_string().contains("Duplicate entry '2147483647'"),
        "{taken}"
    );
    let mut e = mysql(&[]);
    check(
        &mut e,
        &[(
            "INSERT IGNORE INTO p (id, v) VALUES (2147483647, 1), (NULL, 2)",
            2_147_483_647,
            "0",
            "2147483647:1",
        )],
    );
}
