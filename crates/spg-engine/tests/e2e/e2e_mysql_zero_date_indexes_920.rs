//! 9.2.0 — a MySQL zero date in an index: a plain, unique or composite
//! index answers what a scan of the same rows does. The rows each condition
//! finds were measured on MySQL 9.7.4.

use spg_engine::Engine;

use super::e2e_mysql_zero_dates_920::{rows, run};

/// `i` with indexes and `p` without, over the same rows: every thirtieth
/// zero, every fifth one NULL.
fn tables() -> Engine {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    run(&mut e, "SET sql_mode = ''");
    for t in ["i", "p"] {
        run(
            &mut e,
            &format!("CREATE TABLE {t} (id int, d date, dt datetime, g int)"),
        );
    }
    run(&mut e, "CREATE INDEX i_d ON i (d)");
    run(&mut e, "CREATE INDEX i_dt ON i (dt)");
    for n in 1..=600 {
        let d = match n {
            n if n % 5 == 0 => "NULL".to_string(),
            n if n % 30 == 3 => "'0000-00-00'".to_string(),
            n => format!("'20{:02}-0{}-11'", n % 40, n % 9 + 1),
        };
        for t in ["i", "p"] {
            run(
                &mut e,
                &format!("INSERT INTO {t} VALUES ({n}, {d}, {d}, {})", n % 4),
            );
        }
    }
    run(&mut e, "CREATE INDEX i_gd ON i (g, d)");
    run(&mut e, "ANALYZE TABLE i");
    e
}

#[test]
fn an_index_finds_the_rows_a_scan_finds() {
    let mut e = tables();
    let (mut by_index, mut plans) = (0, Vec::new());
    for (cond, found) in [
        ("d = '0000-00-00'", 20),
        ("d = 0", 20),
        ("dt = '0000-00-00 00:00:00'", 20),
        ("d < '2001-12-31'", 35),
        ("d <= '0000-00-00'", 20),
        ("d > '0000-00-00'", 460),
        ("d > '0000-00-00' AND d < '2001-12-31'", 15),
        ("dt BETWEEN '0000-00-00' AND '2001-12-31'", 35),
        ("d IS NULL", 120),
        ("d IS NOT NULL", 480),
        ("d IN ('0000-00-00', '2001-03-11')", 21),
        ("g = 1 AND d = '0000-00-00'", 10),
        ("g = 1 AND d < '2001-12-31'", 25),
    ] {
        let ids = |t: &str| format!("SELECT id FROM {t} WHERE {cond} ORDER BY id");
        let (indexed, scanned) = (rows(&mut e, &ids("i")), rows(&mut e, &ids("p")));
        assert_eq!(indexed, scanned, "{cond}");
        assert_eq!(scanned.len(), found, "{cond}");
        let plan = rows(&mut e, &format!("EXPLAIN SELECT id FROM i WHERE {cond}")).concat();
        by_index += usize::from(plan.contains("Index"));
        plans.push(plan);
    }
    assert!(
        by_index >= 4,
        "only {by_index} conditions read an index: {plans:?}"
    );
}

#[test]
fn a_join_and_an_order_over_an_index_hold_it() {
    let mut e = tables();
    for (i, p) in [
        (
            "SELECT count(*) FROM i a JOIN i b ON a.d = b.d AND a.id < 40",
            "SELECT count(*) FROM p a JOIN p b ON a.d = b.d AND a.id < 40",
        ),
        (
            "SELECT count(*) FROM i a JOIN i b ON a.d = b.dt WHERE a.id = 3",
            "SELECT count(*) FROM p a JOIN p b ON a.d = b.dt WHERE a.id = 3",
        ),
        (
            "SELECT id, d FROM i WHERE d IS NOT NULL ORDER BY d, id LIMIT 200",
            "SELECT id, d FROM p WHERE d IS NOT NULL ORDER BY d, id LIMIT 200",
        ),
        (
            "SELECT min(d), max(d) FROM i",
            "SELECT min(d), max(d) FROM p",
        ),
    ] {
        let want = rows(&mut e, p);
        assert!(!want.is_empty(), "{p}");
        assert_eq!(rows(&mut e, i), want, "{i}");
    }
    let sql = "SELECT count(*) FROM i a JOIN i b ON a.d = b.dt WHERE a.id = 3";
    assert_eq!(rows(&mut e, sql), ["20"]);
}

#[test]
fn a_unique_key_holds_one_zero_date() {
    let mut e = tables();
    run(
        &mut e,
        "CREATE TABLE u (id int, d date, dt datetime, g int, UNIQUE (d), UNIQUE (g, dt))",
    );
    run(
        &mut e,
        "INSERT INTO u VALUES (1, 0, 0, 1), (2, '2020-01-02', 0, 2)",
    );
    for (sql, key) in [
        (
            "INSERT INTO u VALUES (3, '0000-00-00', NULL, 3)",
            "'0000-00-00'",
        ),
        (
            "INSERT INTO u VALUES (3, NULL, 0, 1)",
            "0000-00-00 00:00:00",
        ),
        ("UPDATE u SET d = 0 WHERE id = 2", "'0000-00-00'"),
    ] {
        let got = e.execute(sql).expect_err(sql).to_string();
        assert!(got.contains(key), "{sql}: {got}");
    }
    run(
        &mut e,
        "INSERT INTO u VALUES (4, 0, 0, 1) ON DUPLICATE KEY UPDATE id = 9",
    );
    run(&mut e, "DELETE FROM u WHERE d = 0");
    run(&mut e, "INSERT INTO u VALUES (5, 0, 0, 1)");
    assert_eq!(rows(&mut e, "SELECT id FROM u ORDER BY id"), ["2", "5"]);
}
