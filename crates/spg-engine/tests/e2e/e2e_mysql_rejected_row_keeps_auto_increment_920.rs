//! 9.2.0 — a MySQL INSERT whose first row is refused before it reaches
//! the table takes no AUTO_INCREMENT value: a value too long, out of
//! range or not a number, a NULL into NOT NULL, a CHECK or a foreign key.
//! SPG took the statement's values before reading its rows and kept them,
//! so each such refusal left a gap (ids 1,3,5,7 where MySQL has 1,2,3,4)
//! and moved `LAST_INSERT_ID()`. A duplicate key still takes its value,
//! and a statement refused past its first row keeps the values it took.
//! Expected answers are MySQL 9.7.4's.

use spg_engine::{Engine, QueryResult};

fn one(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap() {
        QueryResult::Rows { rows, .. } => spg_engine::eval::value_to_text(&rows[0].values[0]),
        other => panic!("{other:?}"),
    }
}

/// The ids left, `LAST_INSERT_ID()`, and the counter `information_schema` reports.
fn after(setup: &[&str]) -> (String, String, String) {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in setup {
        // SPG takes triggers in PostgreSQL's words only
        if let Some(pg) = sql.strip_prefix("PG:") {
            e.set_mysql_dialect(false);
            e.execute(pg).unwrap();
            e.set_mysql_dialect(true);
        } else {
            let _ = e.execute(sql);
        }
    }
    (
        one(&mut e, "SELECT GROUP_CONCAT(id ORDER BY id) FROM t"),
        one(&mut e, "SELECT LAST_INSERT_ID()"),
        one(
            &mut e,
            "SELECT auto_increment FROM information_schema.tables WHERE table_name = 't'",
        ),
    )
}

fn want(ids: &str, last: &str, next: &str) -> (String, String, String) {
    (ids.into(), last.into(), next.into())
}

#[test]
fn a_refused_first_row_takes_no_auto_increment_value() {
    let t = "CREATE TABLE t (id int AUTO_INCREMENT PRIMARY KEY, v varchar(3) NOT NULL UNIQUE, \
             n tinyint CHECK (n <> 7), p int, FOREIGN KEY (p) REFERENCES par (id))";
    let par = "CREATE TABLE par (id int PRIMARY KEY)";
    let cases: [(&[&str], _); 6] = [
        (
            &[
                par,
                t,
                "INSERT INTO t (v) VALUES ('a')",
                "INSERT INTO t (v) VALUES ('toolong')",
                "INSERT INTO t (v) VALUES ('b')",
                "INSERT INTO t (v) VALUES (NULL)",
                "INSERT INTO t (v) VALUES ('c')",
                "INSERT INTO t (v, n) VALUES ('d', 'xyz')",
                "INSERT INTO t (v) VALUES ('e')",
                "INSERT INTO t (v, n) VALUES ('f', 999)",
                "INSERT INTO t (v) VALUES ('g')",
            ],
            want("1,2,3,4,5", "5", "6"),
        ),
        (
            &[
                par,
                t,
                "INSERT INTO t (v) VALUES ('a')",
                "INSERT INTO t (v, n) VALUES ('b', 7)",
                "INSERT INTO t (v, p) VALUES ('c', 99)",
            ],
            want("1", "1", "2"),
        ),
        // a duplicate key takes its value
        (
            &[
                par,
                t,
                "INSERT INTO t (v) VALUES ('a')",
                "INSERT INTO t (v) VALUES ('a')",
            ],
            want("1", "1", "3"),
        ),
        (
            &[
                par,
                t,
                "INSERT INTO t (v) VALUES ('a')",
                "INSERT INTO t (v) VALUES ('toolong'), ('x'), ('y')",
                "INSERT INTO t (v) VALUES ('z')",
            ],
            want("1,2", "2", "3"),
        ),
        // past its first row the statement keeps the values it took
        (
            &[
                par,
                t,
                "INSERT INTO t (v) VALUES ('a')",
                "INSERT INTO t (v) VALUES ('x'), ('toolong'), ('y')",
                "INSERT INTO t (v) VALUES ('z')",
            ],
            want("1,5", "5", "6"),
        ),
        (
            &[
                par,
                t,
                "INSERT INTO t (v) VALUES ('a')",
                "INSERT INTO t (v) VALUES ('x'), ('a')",
                "INSERT INTO t (v) VALUES ('z')",
            ],
            want("1,4", "4", "5"),
        ),
    ];
    for (setup, expected) in cases {
        assert_eq!(after(setup), expected, "{setup:?}");
    }
}

/// MySQL writes the rows one at a time: the first row is in once it is
/// past its BEFORE triggers, NOT NULL, CHECK and foreign keys, whichever
/// row SPG's statement-wide checks then find at fault. An AFTER trigger
/// refuses a row that is already in, and a duplicate key in the table a
/// BEFORE trigger writes is not one in the inserted table.
#[test]
fn the_first_row_is_in_once_it_is_written() {
    let t = "CREATE TABLE t (id int AUTO_INCREMENT PRIMARY KEY, v varchar(3) NOT NULL, \
             n int CHECK (n < 5), p int, FOREIGN KEY (p) REFERENCES par (id))";
    let par = "CREATE TABLE par (id int PRIMARY KEY)";
    let lg = "CREATE TABLE lg (v varchar(3) PRIMARY KEY)";
    let tf = "PG:CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS \
              $$ BEGIN INSERT INTO lg VALUES (NEW.v); RETURN NEW; END $$";
    let before = "PG:CREATE TRIGGER tb BEFORE INSERT ON t FOR EACH ROW EXECUTE FUNCTION tf()";
    let after_t = "PG:CREATE TRIGGER ta AFTER INSERT ON t FOR EACH ROW EXECUTE FUNCTION tf()";
    let (a, z) = (
        "INSERT INTO t (v) VALUES ('a')",
        "INSERT INTO t (v) VALUES ('z')",
    );
    let b = "INSERT INTO lg VALUES ('b')";
    let cases: [(&[&str], _); 11] = [
        (
            &[
                par,
                t,
                a,
                "INSERT INTO t (v, n) VALUES ('b', 7), ('c', 1)",
                z,
            ],
            want("1,2", "2", "3"),
        ),
        (
            &[
                par,
                t,
                a,
                "INSERT INTO t (v, n) VALUES ('c', 1), ('b', 7)",
                z,
            ],
            want("1,4", "4", "5"),
        ),
        (
            &[
                par,
                t,
                a,
                "INSERT INTO t (v, p) VALUES ('b', 99), ('c', NULL)",
                z,
            ],
            want("1,2", "2", "3"),
        ),
        (
            &[
                par,
                t,
                a,
                "INSERT INTO t (v, p) VALUES ('c', NULL), ('b', 99)",
                z,
            ],
            want("1,4", "4", "5"),
        ),
        (
            &[par, t, a, "INSERT INTO t (v) VALUES (NULL), ('c')", z],
            want("1,2", "2", "3"),
        ),
        (
            &[
                par,
                lg,
                t,
                a,
                b,
                tf,
                before,
                "INSERT INTO t (v) VALUES ('b')",
                z,
            ],
            want("1,2", "2", "3"),
        ),
        (
            &[
                par,
                lg,
                t,
                a,
                b,
                tf,
                before,
                "INSERT INTO t (v) VALUES ('b'), ('c')",
                z,
            ],
            want("1,2", "2", "3"),
        ),
        (
            &[
                par,
                lg,
                t,
                a,
                b,
                tf,
                before,
                "INSERT INTO t (v) VALUES ('c'), ('b')",
                z,
            ],
            want("1,4", "4", "5"),
        ),
        (
            &[
                par,
                lg,
                t,
                a,
                b,
                tf,
                after_t,
                "INSERT INTO t (v) VALUES ('b')",
                z,
            ],
            want("1,3", "3", "4"),
        ),
        (
            &[
                par,
                lg,
                t,
                a,
                b,
                tf,
                after_t,
                "INSERT INTO t (v) VALUES ('b'), ('c')",
                z,
            ],
            want("1,4", "4", "5"),
        ),
        (
            &[
                par,
                lg,
                t,
                a,
                b,
                tf,
                after_t,
                "INSERT INTO t (v) VALUES ('c'), ('b')",
                z,
            ],
            want("1,4", "4", "5"),
        ),
    ];
    for (setup, expected) in cases {
        assert_eq!(after(setup), expected, "{setup:?}");
    }
}

/// The same with a trigger that raises an error of its own, as MySQL's
/// SIGNAL does: before the row is written it takes no value, after it
/// the value is gone.
#[test]
fn a_raising_trigger_refuses_before_or_after_the_write() {
    let t = "CREATE TABLE t (id int AUTO_INCREMENT PRIMARY KEY, v varchar(3) NOT NULL)";
    let tf = "PG:CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS \
              $$ BEGIN IF NEW.v = 'b' THEN RAISE EXCEPTION 'nope'; END IF; RETURN NEW; END $$";
    let before = "PG:CREATE TRIGGER tb BEFORE INSERT ON t FOR EACH ROW EXECUTE FUNCTION tf()";
    let after_t = "PG:CREATE TRIGGER ta AFTER INSERT ON t FOR EACH ROW EXECUTE FUNCTION tf()";
    let a = "INSERT INTO t (v) VALUES ('a')";
    let z = "INSERT INTO t (v) VALUES ('z')";
    let cases: [(&[&str], _); 4] = [
        (
            &[t, a, tf, before, "INSERT INTO t (v) VALUES ('b')", z],
            want("1,2", "2", "3"),
        ),
        (
            &[t, a, tf, before, "INSERT INTO t (v) VALUES ('b'), ('c')", z],
            want("1,2", "2", "3"),
        ),
        (
            &[t, a, tf, after_t, "INSERT INTO t (v) VALUES ('b')", z],
            want("1,3", "3", "4"),
        ),
        (
            &[
                t,
                a,
                tf,
                after_t,
                "INSERT INTO t (v) VALUES ('b'), ('c')",
                z,
            ],
            want("1,4", "4", "5"),
        ),
    ];
    for (setup, expected) in cases {
        assert_eq!(after(setup), expected, "{setup:?}");
    }
}
