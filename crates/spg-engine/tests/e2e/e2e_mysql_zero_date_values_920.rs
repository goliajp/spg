//! 9.2.0 — a zero date a VALUES cell, an explicit `DEFAULT` or a SET
//! `DEFAULT` gives a date column under `NO_ZERO_DATE`: MySQL 9.7.4 judges
//! the value the cell yields, through a view too, as a written
//! `0000-00-00`. SPG numbers the row by its place in VALUES, where MySQL
//! says row 2 of a single row whose cell holds a subquery.

use spg_engine::Engine;

use super::e2e_mysql_zero_date_writes_920::{LOOSE, STRICT, refused, warned};
use super::e2e_mysql_zero_dates_920::{check, rows, run};

pub(crate) const DATE: &str = "Incorrect date value: '0000-00-00' for column";
pub(crate) const ZERO: &str = "(SELECT d FROM z WHERE id = 1)";

/// `z` holds a zero row 1; `df` defaults to the zero date, `nn` has no
/// default; `v` and `v3` are views over `df` and a DATETIME(3) table.
pub(crate) fn values() -> Engine {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "SET sql_mode = ''",
        "CREATE TABLE z (id int PRIMARY KEY, d date, e date, n int)",
        "INSERT INTO z VALUES (1, '0000-00-00', '0000-00-00', 1), (2, '2020-01-01', 0, 2)",
        "CREATE TABLE c (id int, d date)",
        "CREATE TABLE df (id int PRIMARY KEY, d date DEFAULT '0000-00-00')",
        "INSERT INTO df VALUES (1, '2020-01-01')",
        "CREATE VIEW v AS SELECT id, d FROM df",
        "CREATE TABLE t3 (id int, d datetime(3))",
        "CREATE VIEW v3 AS SELECT id, d FROM t3",
        "CREATE TABLE nn (id int PRIMARY KEY, d date NOT NULL)",
        "INSERT INTO nn VALUES (1, '2020-01-01')",
    ] {
        run(&mut e, sql);
    }
    e
}

/// Each way a zero date reaches a VALUES cell, and `UPDATE … SET d = DEFAULT`,
/// with the id each takes.
fn cells(id: u32) -> Vec<(String, String)> {
    let n = |k: u32| id + k;
    let date = |row: u32| format!("{DATE} 'd' at row {row}");
    vec![
        (
            format!("INSERT INTO c (id, d) VALUES ({}, COALESCE({ZERO}))", n(0)),
            date(1),
        ),
        (
            format!(
                "INSERT INTO c (id, d) VALUES ({}, IF(1, {ZERO}, NULL))",
                n(1)
            ),
            date(1),
        ),
        (
            format!("INSERT INTO c (id, d) VALUES ({}, {ZERO})", n(2)),
            date(1),
        ),
        (
            format!("INSERT INTO c VALUES ({}, COALESCE({ZERO}))", n(3)),
            date(1),
        ),
        (
            format!("REPLACE INTO c (id, d) VALUES ({}, COALESCE({ZERO}))", n(4)),
            date(1),
        ),
        (
            format!(
                "INSERT INTO c VALUES ({}, '2020-01-01'), ({}, '0000-00-00')",
                n(5),
                n(5)
            ),
            date(2),
        ),
        (
            format!("INSERT INTO v (id, d) VALUES ({}, COALESCE({ZERO}))", n(6)),
            date(1),
        ),
        (
            format!("INSERT INTO v (id, d) VALUES ({}, DEFAULT)", n(7)),
            date(1),
        ),
        (
            format!("INSERT INTO df (id, d) VALUES ({}, DEFAULT)", n(8)),
            date(1),
        ),
        (
            format!("INSERT INTO df VALUES ({}, DEFAULT)", n(9)),
            date(1),
        ),
        (
            format!("INSERT INTO v3 VALUES ({}, COALESCE({ZERO}))", n(10)),
            "Incorrect datetime value: '0000-00-00' for column 'd' at row 1".into(),
        ),
        ("UPDATE df SET d = DEFAULT WHERE id = 1".into(), date(1)),
    ]
}

#[test]
fn a_strict_mode_refuses_what_a_cell_yields() {
    let mut e = values();
    run(&mut e, STRICT);
    for (sql, why) in cells(10) {
        refused(&mut e, &sql, &why);
    }
    warned(&mut e, "INSERT INTO df (id) VALUES (3)", &[]);
    check(
        &mut e,
        &[
            ("SELECT count(*) FROM c", &["0"]),
            ("SELECT count(*) FROM t3", &["0"]),
            (
                "SELECT id, d FROM df ORDER BY id",
                &["1|2020-01-01", "3|0000-00-00"],
            ),
        ],
    );
}

#[test]
fn a_loose_mode_stores_it_and_warns() {
    let mut e = values();
    run(&mut e, LOOSE);
    for (sql, why) in cells(10) {
        let at = why.rsplit("for ").next().unwrap_or_default().to_string();
        warned(&mut e, &sql, &[&format!("1264 {at}")]);
    }
    warned(&mut e, "INSERT INTO df (id) VALUES (3)", &[]);
    let zero =
        |ids: &[u32]| -> Vec<String> { ids.iter().map(|id| format!("{id}|0000-00-00")).collect() };
    let mut c = zero(&[10, 11, 12, 13, 14, 15]);
    c.insert(5, "15|2020-01-01".into());
    assert_eq!(rows(&mut e, "SELECT id, d FROM c ORDER BY id, d DESC"), c);
    let df = zero(&[1, 3, 16, 17, 18, 19]);
    assert_eq!(rows(&mut e, "SELECT id, d FROM df ORDER BY id"), df);
    check(
        &mut e,
        &[("SELECT d FROM t3", &["0000-00-00 00:00:00.000"])],
    );
}

#[test]
fn ignore_warns_and_an_implicit_zero_is_not_judged() {
    let mut e = values();
    run(&mut e, STRICT);
    for sql in [
        format!("INSERT IGNORE INTO c VALUES (9, COALESCE({ZERO}))"),
        "INSERT IGNORE INTO df (id, d) VALUES (7, DEFAULT)".into(),
    ] {
        warned(&mut e, &sql, &["1264 column 'd' at row 1"]);
    }
    run(&mut e, LOOSE);
    warned(
        &mut e,
        "UPDATE nn SET d = DEFAULT WHERE id = 1",
        &["1364 Field 'd' doesn't have a default value"],
    );
    check(
        &mut e,
        &[
            ("SELECT id, d FROM c", &["9|0000-00-00"]),
            ("SELECT d FROM df WHERE id = 7", &["0000-00-00"]),
            ("SELECT d FROM nn", &["0000-00-00"]),
        ],
    );
}

/// MySQL runs the row's BEFORE INSERT triggers after reading its values.
#[test]
fn a_table_with_a_before_insert_trigger_judges_it_too() {
    let mut e = values();
    run(&mut e, "CREATE TABLE b (id int, d date)");
    run(
        &mut e,
        "CREATE TRIGGER tb BEFORE INSERT ON b FOR EACH ROW SET NEW.id = NEW.id + 100",
    );
    run(&mut e, STRICT);
    let sql = format!("INSERT INTO b VALUES (1, COALESCE({ZERO}))");
    refused(&mut e, &sql, &format!("{DATE} 'd' at row 1"));
    run(&mut e, LOOSE);
    warned(&mut e, &sql, &["1264 column 'd' at row 1"]);
    check(&mut e, &[("SELECT id, d FROM b", &["101|0000-00-00"])]);
}

/// What is no zero date is written as before: a cell that names an instant
/// is read in the session's zone, and a DEFAULT other than a constant zero
/// is the column's default, without a warning.
#[test]
fn other_cells_are_written_as_they_were() {
    let mut e = Engine::new().with_clock(|| 1_700_000_000_000_000);
    e.set_tz_fns(
        spg_tzif::tz_offset_at,
        spg_tzif::tz_local_to_utc,
        spg_tzif::tz_canonical,
        spg_tzif::tz_abbrev_at,
    );
    e.set_mysql_wire_session();
    for sql in [
        STRICT,
        "SET timezone = 'Asia/Tokyo'",
        "CREATE TABLE s (id int, t timestamp, d date)",
        "CREATE TABLE dd (id int, t timestamp DEFAULT CURRENT_TIMESTAMP, d date DEFAULT '2020-01-01')",
    ] {
        run(&mut e, sql);
    }
    for (id, cell) in [
        (1, "NOW()"),
        (2, "CAST('2020-01-01 00:00:00' AS DATETIME)"),
        (3, "CAST('2020-01-01 00:00:00+05' AS timestamptz)"),
        (4, "COALESCE(NOW())"),
    ] {
        run(
            &mut e,
            &format!("INSERT INTO s VALUES ({id}, {cell}, {cell})"),
        );
    }
    warned(&mut e, "INSERT INTO dd VALUES (1, DEFAULT, DEFAULT)", &[]);
    check(
        &mut e,
        &[
            (
                "SELECT id, t, d FROM s ORDER BY id",
                &[
                    "1|2023-11-15 07:13:20|2023-11-14",
                    "2|2020-01-01 00:00:00|2020-01-01",
                    "3|2020-01-01 04:00:00|2019-12-31",
                    "4|2023-11-15 07:13:20|2023-11-14",
                ],
            ),
            ("SELECT t, d FROM dd", &["2023-11-14 22:13:20|2020-01-01"]),
        ],
    );
}

/// A PostgreSQL session's VALUES are not wrapped: it reads no zero date.
#[test]
fn a_postgresql_session_answers_as_before() {
    let mut e = values();
    e.set_mysql_dialect(false);
    run(
        &mut e,
        &format!("INSERT INTO c (id, d) VALUES (20, {ZERO})"),
    );
    assert_eq!(
        rows(&mut e, "SELECT count(*) FROM c WHERE d < '0001-01-01'"),
        ["1"]
    );
}
