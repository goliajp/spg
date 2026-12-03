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
        let _ = e.execute(sql);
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
