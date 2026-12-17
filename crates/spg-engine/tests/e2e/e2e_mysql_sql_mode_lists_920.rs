//! 9.2.0 — `ANSI` and `TRADITIONAL` in `sql_mode` stand for lists of other
//! modes, which hold too and which `@@sql_mode` names in MySQL's order.
//! SPG kept the one word, so `TRADITIONAL` was not even strict. Every
//! answer here was measured on MySQL 9.7.4.

use spg_engine::Engine;

use super::e2e_mysql_zero_dates_920::{check, rows, run};

const TRADITIONAL: &str = "STRICT_TRANS_TABLES,STRICT_ALL_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,\
     ERROR_FOR_DIVISION_BY_ZERO,TRADITIONAL,NO_ENGINE_SUBSTITUTION";
const ANSI: &str = "REAL_AS_FLOAT,PIPES_AS_CONCAT,ANSI_QUOTES,IGNORE_SPACE,ONLY_FULL_GROUP_BY,ANSI";

fn mysql() -> Engine {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    e
}

#[test]
fn a_combined_mode_is_listed_with_the_modes_it_stands_for() {
    let mut e = mysql();
    let both = format!("{ANSI},{TRADITIONAL}");
    let ansi_zero = format!("{ANSI},NO_ZERO_DATE");
    for (set, listed) in [
        ("TRADITIONAL", TRADITIONAL),
        ("ANSI", ANSI),
        ("traditional,ansi", &both),
        ("NO_ZERO_DATE,ANSI", &ansi_zero),
        ("ONLY_FULL_GROUP_BY,ANSI", ANSI),
        ("STRICT_TRANS_TABLES", "STRICT_TRANS_TABLES"),
        ("", ""),
    ] {
        run(&mut e, &format!("SET sql_mode = '{set}'"));
        assert_eq!(rows(&mut e, "SELECT @@sql_mode"), [listed], "{set}");
        let shown = rows(&mut e, "SHOW VARIABLES LIKE 'sql_mode'");
        assert_eq!(shown, [format!("sql_mode|{listed}")], "{set}");
    }
}

#[test]
fn traditional_refuses_what_its_modes_refuse() {
    let mut e = mysql();
    run(&mut e, "CREATE TABLE t (id int PRIMARY KEY, d date, n int)");
    run(&mut e, "INSERT INTO t VALUES (1, '2020-01-02', 1)");
    run(&mut e, "SET sql_mode = 'traditional'");
    for (sql, why) in [
        (
            "INSERT INTO t VALUES (2, '0000-00-00', 1)",
            "Incorrect date value: '0000-00-00' for column 'd' at row 1",
        ),
        (
            "INSERT INTO t VALUES (2, '2020-00-01', 1)",
            "Incorrect date value: '2020-00-01' for column 'd' at row 1",
        ),
        (
            "INSERT INTO t VALUES (2, NULL, 99999999999)",
            "Out of range value for column 'n' at row 1",
        ),
        ("UPDATE t SET n = 1 / 0", "Division by 0"),
    ] {
        let got = e.execute(sql).expect_err(sql).to_string();
        assert!(got.contains(why), "{sql}: {got}");
    }
    check(&mut e, &[("SELECT * FROM t", &["1|2020-01-02|1"])]);
}

#[test]
fn ansi_reads_double_quotes_as_names_and_groups_fully() {
    let mut e = mysql();
    run(&mut e, "CREATE TABLE t (id int PRIMARY KEY, g int, v int)");
    run(&mut e, "INSERT INTO t VALUES (1, 2, 3), (2, 2, 4)");
    run(&mut e, "SET sql_mode = ''");
    check(&mut e, &[("SELECT \"g\" FROM t WHERE id = 1", &["g"])]);
    run(&mut e, "SET sql_mode = 'ANSI'");
    check(&mut e, &[("SELECT \"g\" FROM t WHERE id = 1", &["2"])]);
    let sql = "SELECT g, v FROM t GROUP BY g";
    assert!(e.execute(sql).is_err(), "{sql}");
}
