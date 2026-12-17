//! 9.2.0 — the zero date `ON DUPLICATE KEY UPDATE` gives a date column
//! under `NO_ZERO_DATE`: MySQL 9.7.4 judges it as a written `0000-00-00`
//! unless it is the column's own value, and stores the implicit zero of a
//! NOT NULL column without a default with warning 1364 only.

use spg_engine::Engine;

use super::e2e_mysql_zero_date_values_920::{DATE, ZERO, values};
use super::e2e_mysql_zero_date_writes_920::{LOOSE, STRICT, refused, warned};
use super::e2e_mysql_zero_dates_920::{check, run};

fn upserts() -> Engine {
    let mut e = values();
    run(
        &mut e,
        "CREATE TABLE ni (id int PRIMARY KEY, n int NOT NULL)",
    );
    run(&mut e, "INSERT INTO ni VALUES (1, 5)");
    e
}

/// Each SET that gives `d` a zero date from elsewhere, each in its own
/// statement on row 1 of the VALUES; the last one two ways.
fn judged() -> Vec<String> {
    let df = "INSERT INTO df (id, d) VALUES (1, '2020-02-02') ON DUPLICATE KEY UPDATE";
    vec![
        "INSERT INTO z (id, d) VALUES (2, '2020-02-02') ON DUPLICATE KEY UPDATE d = e".into(),
        format!("{df} d = {ZERO}"),
        format!("{df} d = DEFAULT"),
        "INSERT INTO df (id) VALUES (1) ON DUPLICATE KEY UPDATE d = VALUES(d)".into(),
    ]
}

/// The column's own value, named three ways.
const OWN: [&str; 3] = ["d = d", "d = z.d", "d = z.D"];

#[test]
fn a_strict_mode_refuses_a_zero_date_from_elsewhere() {
    let mut e = upserts();
    run(&mut e, STRICT);
    for sql in judged() {
        refused(&mut e, &sql, &format!("{DATE} 'd' at row 1"));
    }
    refused(
        &mut e,
        "INSERT INTO z (id, d) VALUES (5, '2020-02-02'), (2, '2020-02-02') \
         ON DUPLICATE KEY UPDATE d = e",
        &format!("{DATE} 'd' at row 2"),
    );
    for own in OWN {
        let sql =
            format!("INSERT INTO z (id, d) VALUES (1, '2020-02-02') ON DUPLICATE KEY UPDATE {own}");
        warned(&mut e, &sql, &[]);
    }
    warned(
        &mut e,
        "INSERT IGNORE INTO df (id, d) VALUES (1, '2020-02-02') ON DUPLICATE KEY UPDATE d = DEFAULT",
        &["1264 column 'd' at row 1"],
    );
    check(
        &mut e,
        &[
            (
                "SELECT id, d FROM z ORDER BY id",
                &["1|0000-00-00", "2|2020-01-01"],
            ),
            ("SELECT id, d FROM df", &["1|0000-00-00"]),
        ],
    );
}

#[test]
fn a_loose_mode_stores_it_and_warns() {
    let mut e = upserts();
    run(&mut e, LOOSE);
    for sql in judged() {
        run(&mut e, "UPDATE df SET d = '2020-01-01'");
        run(&mut e, "UPDATE z SET d = '2020-01-01' WHERE id = 2");
        warned(&mut e, &sql, &["1264 column 'd' at row 1"]);
    }
    run(&mut e, "UPDATE z SET d = '2020-01-01' WHERE id = 2");
    warned(
        &mut e,
        "INSERT INTO z (id, d) VALUES (5, '2020-02-02'), (2, '2020-02-02') \
         ON DUPLICATE KEY UPDATE d = e",
        &["1264 column 'd' at row 2"],
    );
    // MySQL warns 1287 of VALUES() too
    warned(
        &mut e,
        "INSERT INTO df (id, d) VALUES (1, '0000-00-00') ON DUPLICATE KEY UPDATE d = VALUES(d)",
        &["1264 column 'd' at row 1", "1264 column 'd' at row 1"],
    );
    for own in OWN {
        let sql =
            format!("INSERT INTO z (id, d) VALUES (1, '2020-02-02') ON DUPLICATE KEY UPDATE {own}");
        warned(&mut e, &sql, &[]);
    }
    check(
        &mut e,
        &[
            (
                "SELECT id, d FROM z ORDER BY id",
                &["1|0000-00-00", "2|0000-00-00", "5|2020-02-02"],
            ),
            ("SELECT id, d FROM df", &["1|0000-00-00"]),
        ],
    );
}

/// A NOT NULL column without a default takes its type's zero with 1364,
/// as a plain UPDATE gives it; the zero date is not judged as written.
#[test]
fn a_column_without_a_default_takes_its_implicit_zero() {
    let mut e = upserts();
    run(&mut e, LOOSE);
    let none = "1364 Field '{}' doesn't have a default value";
    warned(
        &mut e,
        "INSERT INTO nn VALUES (1, '2002-02-02') ON DUPLICATE KEY UPDATE d = DEFAULT",
        &[&none.replace("{}", "d")],
    );
    warned(
        &mut e,
        "INSERT INTO ni VALUES (1, 6) ON DUPLICATE KEY UPDATE n = DEFAULT",
        &[&none.replace("{}", "n")],
    );
    check(
        &mut e,
        &[
            ("SELECT id, d FROM nn", &["1|0000-00-00"]),
            ("SELECT id, n FROM ni", &["1|0"]),
        ],
    );
    run(&mut e, STRICT);
    refused(
        &mut e,
        "INSERT INTO nn VALUES (1, '2002-02-02') ON DUPLICATE KEY UPDATE d = DEFAULT",
        "Field 'd' doesn't have a default value",
    );
}

/// PostgreSQL has no implicit value: the NULL breaks the NOT NULL column.
#[test]
fn a_postgresql_session_refuses_the_null_default() {
    let mut e = upserts();
    e.set_mysql_dialect(false);
    let sql = "INSERT INTO nn VALUES (1, '2002-02-02') ON CONFLICT (id) DO UPDATE SET d = DEFAULT";
    let got = e.execute(sql).expect_err(sql).to_string();
    assert!(got.contains("null value in column \"d\""), "{got}");
    check(&mut e, &[("SELECT d FROM nn", &["2020-01-01"])]);
}

/// Stated difference: a zero date literal on the right of an assignment is
/// refused in every mode with a date/time field value out of range error;
/// MySQL 9.7.4 stores it with 1264 when strict mode is off.
#[test]
fn a_zero_date_literal_assignment_is_refused_in_every_mode() {
    let mut e = upserts();
    let sql = "INSERT INTO df VALUES (1, '2020-02-02') ON DUPLICATE KEY UPDATE d = '0000-00-00'";
    for mode in [STRICT, LOOSE] {
        run(&mut e, mode);
        refused(
            &mut e,
            sql,
            "date/time field value out of range: \"0000-00-00\"",
        );
    }
    check(&mut e, &[("SELECT id, d FROM df", &["1|2020-01-01"])]);
}
