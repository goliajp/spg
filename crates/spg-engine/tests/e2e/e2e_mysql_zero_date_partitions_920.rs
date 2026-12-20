//! 9.2.0 — a zero date written to a partitioned table under
//! `NO_ZERO_DATE`: each partition numbers a row by its place in the
//! statement, and a zero date on a date partition key lands in the first
//! partition. MySQL 9.7.4's answers, but where a test says it differs.

use spg_engine::{Engine, QueryResult};

use super::e2e_mysql_zero_date_values_920::{DATE, ZERO, values};
use super::e2e_mysql_zero_date_writes_920::{LOOSE, STRICT, refused, warned};
use super::e2e_mysql_zero_dates_920::{check, run};

/// `p` is partitioned on `id`, `r`, `r2` and `t` on the date `d`; `d`
/// defaults to the zero date in `p` and `r`, `e` in `t`.
fn partitioned() -> Engine {
    let mut e = values();
    e.set_mysql_dialect(false);
    for sql in [
        "CREATE TABLE p (id int, d date) PARTITION BY RANGE (id)",
        "CREATE TABLE p0 PARTITION OF p FOR VALUES FROM (MINVALUE) TO (100)",
        "CREATE TABLE p1 PARTITION OF p FOR VALUES FROM (100) TO (1000)",
        "CREATE TABLE r (id int, d date) PARTITION BY RANGE (d)",
        "CREATE TABLE r2 (id int, d date, e date) PARTITION BY RANGE (d)",
        "CREATE TABLE t (id int, d date NOT NULL, e date, PRIMARY KEY (id, d)) \
         PARTITION BY RANGE (d)",
    ] {
        run(&mut e, sql);
    }
    for t in ["r", "r2", "t"] {
        run(
            &mut e,
            &format!(
                "CREATE TABLE {t}_0 PARTITION OF {t} FOR VALUES FROM (MINVALUE) TO ('2020-01-01')"
            ),
        );
        run(
            &mut e,
            &format!(
                "CREATE TABLE {t}_1 PARTITION OF {t} FOR VALUES FROM ('2020-01-01') TO (MAXVALUE)"
            ),
        );
    }
    e.set_mysql_dialect(true);
    for sql in [
        "ALTER TABLE p ALTER d SET DEFAULT '0000-00-00'",
        "ALTER TABLE r ALTER d SET DEFAULT '0000-00-00'",
        "ALTER TABLE t ALTER e SET DEFAULT '0000-00-00'",
        "INSERT INTO p VALUES (1, '0000-00-00')",
        "INSERT INTO t VALUES (2, '2000-01-01', '2001-01-01')",
    ] {
        run(&mut e, sql);
    }
    e
}

#[test]
fn a_partition_judges_a_written_default_but_not_an_omitted_one() {
    let mut e = partitioned();
    run(&mut e, STRICT);
    warned(&mut e, "INSERT INTO p (id) VALUES (3)", &[]);
    refused(
        &mut e,
        "INSERT INTO p (id, d) VALUES (4, DEFAULT)",
        &format!("{DATE} 'd' at row 1"),
    );
    // moving a row to another partition writes none of its columns anew
    let moved = e.execute("UPDATE p SET id = 200 WHERE id = 1").unwrap();
    assert!(matches!(moved, QueryResult::CommandOk { affected: 1, .. }));
    assert_eq!(e.mysql_warnings().len(), 0);
    run(&mut e, LOOSE);
    warned(
        &mut e,
        "INSERT INTO p (id, d) VALUES (14, DEFAULT)",
        &["1264 column 'd' at row 1"],
    );
    check(
        &mut e,
        &[(
            "SELECT id, d FROM p ORDER BY id",
            &["3|0000-00-00", "14|0000-00-00", "200|0000-00-00"],
        )],
    );
}

#[test]
fn a_partition_numbers_a_row_by_its_place_in_the_statement() {
    let mut e = partitioned();
    let upsert = "INSERT INTO t (id, d) VALUES (1, '2021-01-01'), (2, '2000-01-01') \
                  ON DUPLICATE KEY UPDATE e = VALUES(e)";
    run(&mut e, STRICT);
    // a stated difference for r: mysql 9.7.4 reports its pruning error at row 1
    for sql in [
        "INSERT INTO r VALUES (1, '2021-01-01'), (2, DEFAULT)",
        upsert,
    ] {
        let column = if sql == upsert { 'e' } else { 'd' };
        refused(&mut e, sql, &format!("{DATE} '{column}' at row 2"));
    }
    run(&mut e, LOOSE);
    warned(
        &mut e,
        "INSERT INTO r VALUES (1, '2021-01-01'), (2, DEFAULT)",
        &["1264 column 'd' at row 2"],
    );
    warned(&mut e, upsert, &["1264 column 'e' at row 2"]);
    check(
        &mut e,
        &[
            (
                "SELECT id, d FROM r ORDER BY id",
                &["1|2021-01-01", "2|0000-00-00"],
            ),
            (
                "SELECT id, d, e FROM t ORDER BY id",
                &["1|2021-01-01|0000-00-00", "2|2000-01-01|0000-00-00"],
            ),
        ],
    );
}

/// A stated difference: the partitions are written in the order of their
/// names, so of two failing rows SPG reports the later one here, and lists
/// the warnings in that order. MySQL 9.7.4 reports row 1, and warns of row
/// 1, then row 2.
#[test]
fn two_partitions_report_their_rows_in_partition_order() {
    let mut e = partitioned();
    let sql = "INSERT INTO r2 VALUES (1, '2021-01-01', '0000-00-00'), \
               (2, '2000-01-01', '0000-00-00')";
    run(&mut e, STRICT);
    refused(&mut e, sql, &format!("{DATE} 'e' at row 2"));
    run(&mut e, LOOSE);
    warned(
        &mut e,
        sql,
        &["1264 column 'e' at row 2", "1264 column 'e' at row 1"],
    );
}

/// The zero date sorts before every date, in the first partition. Under a
/// loose mode MySQL also warns 1292 of the written key as it prunes the
/// partitions; SPG gives 1264 only.
#[test]
fn a_zero_date_partition_key_lands_in_the_first_partition() {
    let mut e = partitioned();
    let written = [
        "INSERT INTO r (id, d) VALUES (1, DEFAULT)".to_string(),
        "INSERT INTO r VALUES (3, '0000-00-00')".into(),
        format!("INSERT INTO r VALUES (4, COALESCE({ZERO}))"),
        "INSERT INTO r SELECT id + 4, d FROM z WHERE id = 1".into(),
    ];
    run(&mut e, STRICT);
    for sql in &written {
        refused(&mut e, sql, &format!("{DATE} 'd' at row 1"));
    }
    warned(&mut e, "INSERT INTO r (id) VALUES (2)", &[]);
    run(&mut e, LOOSE);
    for sql in &written {
        warned(&mut e, sql, &["1264 column 'd' at row 1"]);
    }
    let zero = "0000-00-00";
    check(
        &mut e,
        &[(
            "SELECT id, d FROM r_0 ORDER BY id",
            &[
                &format!("1|{zero}") as &str,
                &format!("2|{zero}"),
                &format!("3|{zero}"),
                &format!("4|{zero}"),
                &format!("5|{zero}"),
            ],
        )],
    );
}
