//! 9.2.0 — what a MySQL date is compared as beside a string or a number, the
//! zero date among them. Every answer here was measured on MySQL 9.7.4.

use super::e2e_mysql_zero_dates_920::{check, my, rows, run};

#[test]
fn a_string_column_is_read_as_a_date_beside_it() {
    let mut e = my();
    run(
        &mut e,
        "INSERT INTO z VALUES (3, 0, 0, NULL, '0000-0-0'), (4, 0, 0, NULL, '0000-00-00 00:00:00')",
    );
    for (cond, ids) in [
        ("s = CAST('0000-00-00' AS DATE)", "1,3,4"),
        ("s = CAST('0000-00-00 00:00:00' AS DATETIME)", "1,3,4"),
        ("s = '0000-00-00'", "1"),
    ] {
        let sql = format!("SELECT group_concat(id ORDER BY id) FROM z WHERE {cond}");
        assert_eq!(rows(&mut e, &sql), [ids], "{cond}");
    }
}

#[test]
fn a_trigger_and_a_view_read_it_as_a_date() {
    let mut e = my();
    for sql in [
        "INSERT INTO z VALUES (3, 0, 0, NULL, '0000-0-0'), (4, 0, 0, NULL, '0000-00-00 00:00:00')",
        "CREATE TABLE c (n int)",
        "CREATE TRIGGER c_n BEFORE INSERT ON c FOR EACH ROW \
         SET NEW.n = (SELECT count(*) FROM z WHERE s = CAST('0000-00-00' AS DATE))",
        "INSERT INTO c VALUES (0)",
        "CREATE VIEW v AS SELECT id FROM z WHERE s = CAST('0000-00-00' AS DATE)",
    ] {
        run(&mut e, sql);
    }
    check(
        &mut e,
        &[
            ("SELECT n FROM c", &["3"]),
            ("SELECT count(*) FROM v", &["3"]),
        ],
    );
}

#[test]
fn a_date_compares_with_a_number_by_its_digits() {
    let mut e = my();
    run(
        &mut e,
        "CREATE TABLE n (id int, d date, dt datetime, KEY (d), KEY (dt))",
    );
    run(
        &mut e,
        "INSERT INTO n VALUES (1, '2020-01-02', '2020-01-02 03:04:05'), (2, '1970-01-03', NULL)",
    );
    for (cond, ids) in [
        ("d = 20200102", "1"),
        // an index holds days: 2 is none of them
        ("d = 2", "NULL"),
        ("d > 19700103", "1"),
        ("d IN (19700103, 5)", "2"),
        ("dt = 20200102030405", "1"),
        ("dt < 20200102030405.5", "1"),
        ("19700103 = d", "2"),
    ] {
        let sql = format!("SELECT group_concat(id ORDER BY id) FROM n WHERE {cond}");
        assert_eq!(rows(&mut e, &sql), [ids], "{cond}");
    }
    check(
        &mut e,
        &[
            (
                "SELECT count(*) FROM n JOIN (SELECT 20200102 AS k) q ON n.d = q.k",
                &["1"],
            ),
            (
                "SELECT cast(d AS signed), cast(dt AS unsigned) FROM n WHERE id = 1",
                &["20200102|20200102030405"],
            ),
        ],
    );
}
