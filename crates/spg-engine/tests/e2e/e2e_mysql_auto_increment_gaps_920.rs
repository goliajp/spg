//! 9.2.0 — MySQL's AUTO_INCREMENT does not hand a value out twice: an
//! INSERT of n rows takes its n values before any row is read and keeps
//! them whatever becomes of it, so a statement that fails partway, one
//! that meets a duplicate key, one that updates on a duplicate and one
//! whose transaction rolls back each leave a gap. SPG derived the next
//! value from the rows the table held, so the values a failed statement
//! had used were given out again. Expected ids are MySQL 9.7.4's
//! (innodb_autoinc_lock_mode 2, its default).

use spg_engine::{Engine, QueryResult};

fn ids(setup: &[&str]) -> String {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in setup {
        let _ = e.execute(sql);
    }
    match e
        .execute("SELECT GROUP_CONCAT(id ORDER BY id) FROM t")
        .unwrap()
    {
        QueryResult::Rows { rows, .. } => spg_engine::eval::value_to_text(&rows[0].values[0]),
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_auto_increment_value_is_not_handed_out_twice() {
    let table = "CREATE TABLE t (id int AUTO_INCREMENT PRIMARY KEY, v int UNIQUE)";
    for (setup, want) in [
        (
            &[
                table,
                "INSERT INTO t (v) VALUES (1)",
                "INSERT INTO t (v) VALUES (2), (1 / 0)",
                "INSERT INTO t (v) VALUES (3)",
            ][..],
            "1,4",
        ),
        (
            &[
                table,
                "INSERT INTO t (v) VALUES (1)",
                "INSERT INTO t (v) VALUES (1)",
                "INSERT INTO t (v) VALUES (2)",
            ][..],
            "1,3",
        ),
        (
            &[
                table,
                "INSERT INTO t (v) VALUES (1)",
                "BEGIN",
                "INSERT INTO t (v) VALUES (2)",
                "ROLLBACK",
                "INSERT INTO t (v) VALUES (3)",
            ][..],
            "1,3",
        ),
        (
            &[
                table,
                "INSERT INTO t (v) VALUES (1), (2), (3)",
                "DELETE FROM t WHERE id = 3",
                "INSERT INTO t (v) VALUES (4)",
            ][..],
            "1,2,4",
        ),
        (
            &[
                table,
                "INSERT INTO t (v) VALUES (1)",
                "INSERT INTO t (v) VALUES (1) ON DUPLICATE KEY UPDATE v = 1",
                "INSERT INTO t (v) VALUES (2)",
            ][..],
            "1,3",
        ),
    ] {
        assert_eq!(ids(setup), want, "{setup:?}");
    }
}
