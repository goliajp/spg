//! 9.2.0 — a stored `0000-00-00` written to a date column under
//! `NO_ZERO_DATE`: MySQL judges it as the literal, an error under a strict
//! mode and a warning elsewhere, but a column given its own value, or left
//! to its default, keeps it. Every answer here was measured on MySQL 9.7.4,
//! but one stated difference.

use spg_engine::Engine;

use super::e2e_mysql_zero_dates_920::{check, rows, run};

/// Rows 1 and 3 hold zeros, row 2 a day; all stored under `sql_mode = ''`.
fn zeros() -> Engine {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "SET sql_mode = ''",
        "CREATE TABLE z (id int PRIMARY KEY, d date, dt datetime(3), d2 date, dt2 datetime, \
         s varchar(30), n bigint)",
        "INSERT INTO z (id, d, dt) VALUES (1, 0, 0), (2, '2020-01-02', '2020-01-02 03:04:05'), \
         (3, 0, 0)",
        "CREATE TABLE c (id int, d date, dt datetime, s varchar(30), n bigint)",
    ] {
        run(&mut e, sql);
    }
    e
}

pub(crate) const STRICT: &str = "SET sql_mode = 'STRICT_TRANS_TABLES,NO_ZERO_DATE'";
pub(crate) const LOOSE: &str = "SET sql_mode = 'NO_ZERO_DATE'";

pub(crate) fn refused(e: &mut Engine, sql: &str, why: &str) {
    let got = e.execute(sql).expect_err(sql).to_string();
    assert!(got.contains(why), "{sql}: {got}");
}

pub(crate) fn warned(e: &mut Engine, sql: &str, warnings: &[&str]) {
    run(e, sql);
    let got: Vec<_> = (e.mysql_warnings().iter())
        .map(|w| {
            let at = w.message.trim_start_matches("Out of range value for ");
            format!("{} {at}", w.code)
        })
        .collect();
    assert_eq!(got, warnings, "{sql}");
}

#[test]
fn a_strict_mode_refuses_a_zero_date_read_from_elsewhere() {
    let mut e = zeros();
    run(&mut e, STRICT);
    let date = "Incorrect date value: '0000-00-00' for column";
    for (sql, why) in [
        (
            "INSERT INTO c (id, d) SELECT id, d FROM z WHERE id = 1",
            format!("{date} 'd' at row 1"),
        ),
        (
            "INSERT INTO c (id, d) SELECT id, d FROM z WHERE id > 1 ORDER BY id",
            format!("{date} 'd' at row 2"),
        ),
        (
            "INSERT INTO c (id, dt) SELECT id, dt FROM z WHERE id = 1",
            "Incorrect datetime value: '0000-00-00 00:00:00' for column 'dt' at row 1".into(),
        ),
        (
            "INSERT INTO c (id, dt) SELECT id, d FROM z WHERE id = 1",
            "Incorrect datetime value: '0000-00-00' for column 'dt' at row 1".into(),
        ),
        (
            "REPLACE INTO c (id, d) SELECT id, d FROM z WHERE id = 1",
            format!("{date} 'd' at row 1"),
        ),
        (
            "INSERT INTO c (id, d) VALUES (1, (SELECT d FROM z WHERE id = 1))",
            format!("{date} 'd'"),
        ),
        (
            "CREATE TABLE a AS SELECT d FROM z WHERE id = 3",
            format!("{date} 'd' at row 1"),
        ),
        (
            "CREATE TABLE a AS SELECT id, d FROM z WHERE id > 1 ORDER BY id",
            format!("{date} 'd' at row 2"),
        ),
        (
            "CREATE TABLE a AS SELECT dt FROM z WHERE id = 1",
            "Incorrect datetime value: '0000-00-00 00:00:00.000' for column 'dt' at row 1".into(),
        ),
        (
            "CREATE TABLE a AS SELECT min(d) m FROM z",
            format!("{date} 'm' at row 1"),
        ),
        (
            "UPDATE z SET d2 = d WHERE id = 1",
            format!("{date} 'd2' at row 1"),
        ),
        (
            "UPDATE z SET dt2 = dt WHERE id = 1",
            "Incorrect datetime value: '0000-00-00 00:00:00' for column 'dt2' at row 1".into(),
        ),
        (
            "UPDATE z SET dt2 = d WHERE id = 1",
            "Incorrect datetime value: '0000-00-00' for column 'dt2' at row 1".into(),
        ),
        (
            "UPDATE z SET d = coalesce(d) WHERE id = 1",
            format!("{date} 'd' at row 1"),
        ),
        (
            "ALTER TABLE z MODIFY d datetime",
            "Incorrect datetime value: '0000-00-00' for column 'd' at row 1".into(),
        ),
    ] {
        refused(&mut e, sql, &why);
    }
    check(
        &mut e,
        &[
            ("SELECT count(*) FROM c", &["0"]),
            ("SELECT d2, dt2 FROM z WHERE id = 1", &["NULL|NULL"]),
        ],
    );
    assert!(
        e.execute("SELECT * FROM a").is_err(),
        "the table was not made"
    );
}

#[test]
fn a_strict_mode_keeps_a_column_s_own_zero_date_and_its_default() {
    let mut e = zeros();
    run(
        &mut e,
        "CREATE TABLE f (id int, d date NOT NULL DEFAULT '0000-00-00', n int)",
    );
    run(&mut e, STRICT);
    for sql in [
        "UPDATE z SET d = d",
        "UPDATE z SET d = z.d, dt = dt, n = 1",
        "UPDATE z SET d = (d) WHERE id = 1",
        "UPDATE z x SET x.d = x.d WHERE x.id = 1",
        "UPDATE z SET s = d, n = d WHERE id = 1",
        "INSERT INTO c (id, s, n) SELECT id, d, dt FROM z WHERE id = 1",
        "INSERT INTO f (id) VALUES (1)",
        "INSERT INTO f (id, n) SELECT 2, 3",
        "ALTER TABLE z MODIFY d date",
        "ALTER TABLE z ADD COLUMN more int",
        "CREATE TABLE a AS SELECT concat(d) AS t FROM z WHERE id = 1",
    ] {
        warned(&mut e, sql, &[]);
    }
    check(
        &mut e,
        &[
            (
                "SELECT d, dt, s, n FROM z WHERE id = 1",
                &["0000-00-00|0000-00-00 00:00:00.000|0000-00-00|0"],
            ),
            ("SELECT s, n FROM c", &["0000-00-00|0"]),
            (
                "SELECT id, d FROM f ORDER BY id",
                &["1|0000-00-00", "2|0000-00-00"],
            ),
            ("SELECT t FROM a", &["0000-00-00"]),
        ],
    );
}

#[test]
fn a_loose_mode_stores_it_and_warns() {
    let mut e = zeros();
    run(&mut e, LOOSE);
    for (sql, warnings) in [
        (
            "INSERT INTO c (id, d, dt) SELECT id, d, dt FROM z WHERE id > 1 ORDER BY id",
            &["1264 column 'd' at row 2", "1264 column 'dt' at row 2"][..],
        ),
        (
            "UPDATE z SET d2 = d, d = d WHERE id = 1",
            &["1264 column 'd2' at row 1"],
        ),
        (
            "CREATE TABLE a AS SELECT id, d, dt FROM z ORDER BY id",
            &[
                "1264 column 'd' at row 1",
                "1264 column 'dt' at row 1",
                "1264 column 'd' at row 3",
                "1264 column 'dt' at row 3",
            ],
        ),
    ] {
        warned(&mut e, sql, warnings);
    }
    run(&mut e, STRICT);
    warned(
        &mut e,
        "INSERT IGNORE INTO c (id, d) SELECT id, d FROM z WHERE id = 1",
        &["1264 column 'd' at row 1"],
    );
    warned(
        &mut e,
        "UPDATE IGNORE z SET d2 = d WHERE id = 3",
        &["1264 column 'd2' at row 1"],
    );
    check(
        &mut e,
        &[
            (
                "SELECT id, d FROM c ORDER BY id",
                &["1|0000-00-00", "2|2020-01-02", "3|0000-00-00"],
            ),
            (
                "SELECT d, dt FROM a WHERE id = 1",
                &["0000-00-00|0000-00-00 00:00:00.000"],
            ),
            (
                "SELECT d2 FROM z ORDER BY id",
                &["0000-00-00", "NULL", "0000-00-00"],
            ),
        ],
    );
}

#[test]
fn a_source_row_of_another_table_gives_it_anew() {
    let mut e = zeros();
    run(&mut e, "CREATE TABLE y (id int PRIMARY KEY, d date)");
    run(
        &mut e,
        "INSERT INTO y VALUES (1, '2020-01-02'), (2, '2020-01-02')",
    );
    run(&mut e, STRICT);
    refused(
        &mut e,
        "UPDATE y, z SET y.d = z.d WHERE y.id = z.id AND z.id = 1",
        "Incorrect date value: '0000-00-00' for column 'd' at row 1",
    );
    check(&mut e, &[("SELECT d FROM y WHERE id = 1", &["2020-01-02"])]);
}

/// A stated difference, not MySQL's answer: a multi-table UPDATE giving a
/// column its own zero date keeps it. MySQL 9.7.4 takes `UPDATE z, y SET
/// z.d = z.d` alone, but refuses these three with 1292 under a strict mode
/// and warns 1264 elsewhere, as its plan writes the first table's rows
/// through a temporary one.
#[test]
fn a_multi_table_update_keeps_a_column_s_own_zero_date() {
    let mut e = zeros();
    run(&mut e, "CREATE TABLE y (id int PRIMARY KEY, d date)");
    run(&mut e, "INSERT INTO y VALUES (1, NULL), (3, NULL)");
    for mode in [STRICT, LOOSE] {
        run(&mut e, mode);
        for sql in [
            "UPDATE z, y SET z.d = z.d WHERE y.id = z.id",
            "UPDATE z JOIN y ON z.id = y.id SET z.d = z.d",
            "UPDATE z a JOIN z b ON a.id = b.id SET a.d = a.d WHERE a.id = 1",
        ] {
            warned(&mut e, sql, &[]);
        }
    }
    let zero = "0000-00-00";
    check(
        &mut e,
        &[("SELECT d FROM z ORDER BY id", &[zero, "2020-01-02", zero])],
    );
}

#[test]
fn a_generated_column_and_a_trigger_judge_it() {
    let mut e = zeros();
    for sql in [
        "CREATE TABLE g (id int PRIMARY KEY, d date, n int, same date AS (d) STORED)",
        "CREATE TABLE h (id int PRIMARY KEY, d date, n int, other datetime AS (d) STORED)",
        "INSERT INTO g (id, d) VALUES (1, 0)",
        "INSERT INTO h (id, d) VALUES (1, 0)",
        "CREATE TABLE w (id int PRIMARY KEY, d date, e date)",
        "INSERT INTO w VALUES (1, 0, '2020-01-02')",
        STRICT,
        "CREATE TRIGGER w1 BEFORE UPDATE ON w FOR EACH ROW SET NEW.e = OLD.d",
        "UPDATE g SET n = 2",
    ] {
        run(&mut e, sql);
    }
    refused(
        &mut e,
        "UPDATE h SET n = 2",
        "Incorrect datetime value: '0000-00-00' for column 'other' at row 1",
    );
    refused(
        &mut e,
        "UPDATE w SET id = 2",
        "Incorrect date value: '0000-00-00' for column 'e' at row 1",
    );
    run(&mut e, "DROP TRIGGER w1");
    run(
        &mut e,
        "CREATE TRIGGER w2 BEFORE UPDATE ON w FOR EACH ROW SET NEW.d = NEW.d",
    );
    run(&mut e, "UPDATE w SET id = 2");
    run(&mut e, LOOSE);
    warned(
        &mut e,
        "UPDATE h SET n = 3",
        &["1264 column 'other' at row 1"],
    );
    assert_eq!(rows(&mut e, "SELECT same FROM g"), ["0000-00-00"]);
    assert_eq!(rows(&mut e, "SELECT * FROM w"), ["2|0000-00-00|2020-01-02"]);
}
