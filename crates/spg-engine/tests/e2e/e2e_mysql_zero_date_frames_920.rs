//! 9.2.0 — RANGE frames of an interval over MySQL's zero dates. An interval
//! from `0000-00-00` is NULL, which MySQL takes as past every date, and the
//! edge of a frame never moves back from one row to the next. Every answer
//! here was measured on MySQL 9.7.4.

use spg_engine::Engine;

use super::e2e_mysql_zero_dates_920::check;

fn dates() -> Engine {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "SET sql_mode = ''",
        "CREATE TABLE f (id int PRIMARY KEY, d date NOT NULL, dt datetime NOT NULL)",
        "INSERT INTO f VALUES (1, '0000-00-00', 0), (2, '2020-01-02', '2020-01-02 03:04:05'), \
         (3, '1960-01-01', '1960-01-01'), (4, '1960-01-02', '1960-01-02'), \
         (5, '1980-01-01', '1980-01-01')",
    ] {
        e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x}"));
    }
    e
}

#[test]
fn an_interval_from_a_zero_date_is_past_every_date() {
    let mut e = dates();
    for (over, counts) in [
        (
            "ORDER BY d RANGE BETWEEN UNBOUNDED PRECEDING AND INTERVAL 1 DAY FOLLOWING",
            [5, 5, 5, 5, 5],
        ),
        (
            "ORDER BY d RANGE BETWEEN INTERVAL 1 DAY PRECEDING AND CURRENT ROW",
            [0, 0, 0, 0, 0],
        ),
        (
            "ORDER BY dt RANGE BETWEEN CURRENT ROW AND INTERVAL 1 DAY FOLLOWING",
            [5, 1, 4, 3, 2],
        ),
        (
            "ORDER BY d DESC RANGE BETWEEN UNBOUNDED PRECEDING AND INTERVAL 1 DAY FOLLOWING",
            [4, 1, 4, 4, 2],
        ),
        (
            "ORDER BY dt DESC RANGE BETWEEN INTERVAL 1 DAY PRECEDING AND CURRENT ROW",
            [3, 1, 2, 1, 1],
        ),
        (
            "PARTITION BY id ORDER BY d DESC RANGE BETWEEN INTERVAL 1 DAY PRECEDING AND \
             UNBOUNDED FOLLOWING",
            [1, 1, 1, 1, 1],
        ),
        (
            "PARTITION BY id ORDER BY d DESC RANGE BETWEEN UNBOUNDED PRECEDING AND \
             INTERVAL 1 DAY FOLLOWING",
            [0, 1, 1, 1, 1],
        ),
    ] {
        let sql = format!("SELECT id, count(*) OVER ({over}) FROM f ORDER BY id");
        let want: Vec<String> = (1..)
            .zip(counts)
            .map(|(id, n)| format!("{id}|{n}"))
            .collect();
        let want: Vec<&str> = want.iter().map(String::as_str).collect();
        check(&mut e, &[(&sql, &want)]);
    }
}

/// The same over days beside each other, with a zero date on either side.
#[test]
fn a_frame_of_adjacent_days_leaves_the_zero_dates_out() {
    let mut e = dates();
    for sql in [
        "CREATE TABLE n (id int PRIMARY KEY, d date NOT NULL, dt datetime NOT NULL)",
        "INSERT INTO n VALUES (1, 0, 0), (2, '2020-01-02', '2020-01-02'), \
         (3, '2020-01-03', '2020-01-03'), (4, 0, 0)",
    ] {
        e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x}"));
    }
    for (over, want) in [
        (
            "ORDER BY d RANGE BETWEEN INTERVAL 1 DAY PRECEDING AND CURRENT ROW",
            ["1|0", "2|0", "3|0", "4|0"],
        ),
        (
            "ORDER BY dt RANGE BETWEEN INTERVAL 1 DAY PRECEDING AND INTERVAL 1 DAY FOLLOWING",
            ["1|0", "2|0", "3|0", "4|0"],
        ),
        (
            "ORDER BY d DESC RANGE BETWEEN INTERVAL 1 DAY PRECEDING AND CURRENT ROW",
            ["1|4", "2|2", "3|1", "4|4"],
        ),
        (
            "ORDER BY d RANGE BETWEEN UNBOUNDED PRECEDING AND INTERVAL 1 DAY FOLLOWING",
            ["1|4", "2|4", "3|4", "4|4"],
        ),
    ] {
        let sql = format!("SELECT id, count(*) OVER ({over}) FROM n ORDER BY id");
        check(&mut e, &[(&sql, &want)]);
    }
}

#[test]
fn postgresql_counts_no_interval_from_it() {
    let mut e = dates();
    e.set_mysql_dialect(false);
    let sql = "SELECT count(*) OVER (ORDER BY d RANGE BETWEEN INTERVAL '1 day' PRECEDING AND \
               CURRENT ROW) FROM f";
    let (code, text) = spg_engine::sqlstate::error_to_wire(&e.execute(sql).unwrap_err());
    assert_eq!(code, "22008", "{text}");
    assert!(
        text.contains("MySQL zero date '0000-00-00' cannot be represented as date"),
        "{text}"
    );
}
