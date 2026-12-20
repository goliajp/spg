//! 9.2.0 — `UPDATE t SET c = NULL` of a NOT NULL column in a MySQL session:
//! outside strict mode the type's implicit value with warning 1048, where
//! SPG refused the statement; and what hangs on it, the order SET's items
//! are read in, BEFORE triggers and `ON UPDATE CURRENT_TIMESTAMP`. Expected
//! answers are MySQL 9.7.4's.

use std::cell::Cell;

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

pub(crate) const DAY: i64 = 86_400_000_000;

std::thread_local! {
    static NOW: Cell<i64> = const { Cell::new(19_000 * DAY) };
}

pub(crate) fn on_day(d: i64) {
    NOW.with(|n| n.set(d * DAY));
}

pub(crate) fn mysql(mode: &str) -> Engine {
    let mut e = Engine::new().with_clock(|| NOW.with(Cell::get));
    e.set_mysql_wire_session();
    run(&mut e, "SET time_zone = '+00:00'");
    set_mode(&mut e, mode);
    e
}

pub(crate) fn set_mode(e: &mut Engine, mode: &str) {
    run(e, &format!("SET sql_mode = '{mode}'"));
}

/// The rows changed.
pub(crate) fn run(e: &mut Engine, sql: &str) -> usize {
    match e.execute(sql) {
        Ok(QueryResult::CommandOk { affected, .. }) => affected,
        other => panic!("{sql}: {other:?}"),
    }
}

pub(crate) fn values(e: &mut Engine, sql: &str) -> Vec<Vec<Value<'static>>> {
    match e.execute(sql).unwrap() {
        QueryResult::Rows { rows, .. } => rows.into_iter().map(|r| r.values).collect(),
        other => panic!("{other:?}"),
    }
}

pub(crate) fn rows(e: &mut Engine, sql: &str) -> Vec<String> {
    (values(e, sql).iter())
        .map(|r| {
            let cells: Vec<String> = r.iter().map(spg_engine::eval::value_to_text).collect();
            cells.join("|")
        })
        .collect()
}

fn refused(e: &mut Engine, sql: &str) -> String {
    e.execute(sql).unwrap_err().to_string()
}

/// The column a 1048 refusal names.
pub(crate) fn refused_null(e: &mut Engine, sql: &str) -> String {
    let m = refused(e, sql);
    let (_, rest) = (m.split_once("null value in column \"")).unwrap_or_else(|| panic!("{m}"));
    rest.split('"').next().unwrap().to_string()
}

pub(crate) fn warned(e: &mut Engine) -> Vec<(i32, String)> {
    (values(e, "SHOW WARNINGS").into_iter())
        .map(|r| {
            let Value::Int(code) = r[1] else {
                panic!("{r:?}")
            };
            (code, spg_engine::eval::value_to_text(&r[2]))
        })
        .collect()
}

pub(crate) fn nulls(cols: &[&str]) -> Vec<(i32, String)> {
    (cols.iter())
        .map(|c| (1048, format!("Column '{c}' cannot be null")))
        .collect()
}

#[test]
fn every_type_stores_its_implicit_value() {
    let mut e = mysql("");
    let cells: [(&str, &str, &str, Value<'static>); 25] = [
        ("i", "INT DEFAULT 5", "1", Value::Int(0)),
        ("ti", "TINYINT", "1", Value::SmallInt(0)),
        ("tu", "TINYINT UNSIGNED", "1", Value::SmallInt(0)),
        ("mi", "MEDIUMINT", "1", Value::Int(0)),
        ("bi", "BIGINT", "1", Value::BigInt(0)),
        ("bu", "BIGINT UNSIGNED", "1", Value::numeric(0, 0)),
        ("dc", "DECIMAL(10,3)", "1", Value::numeric(0, 3)),
        ("f", "FLOAT", "1", Value::Real(0.0)),
        ("db", "DOUBLE", "1", Value::Float(0.0)),
        ("s", "VARCHAR(5) DEFAULT 'q'", "'x'", Value::text("")),
        ("tx", "TEXT", "'x'", Value::text("")),
        ("e", "ENUM('a','b')", "'a'", Value::text("")),
        ("st", "SET('a','b')", "'a'", Value::text("")),
        ("b", "BLOB", "'x'", Value::bytes(vec![])),
        ("vb", "VARBINARY(4)", "'x'", Value::bytes(vec![])),
        ("bn", "BINARY(3)", "'x'", Value::bytes(vec![0, 0, 0])),
        ("tm", "TIME(3)", "'01:00:00'", Value::Time(0)),
        ("yr", "YEAR", "2000", Value::Year(0)),
        ("d", "DATE", "'2020-01-01'", Value::ZeroDate),
        (
            "dt",
            "DATETIME",
            "'2020-01-01 00:00:00'",
            Value::ZeroTimestamp,
        ),
        (
            "d3",
            "DATETIME(3)",
            "'2020-01-01 00:00:00'",
            Value::ZeroTimestamp,
        ),
        (
            "ts",
            "TIMESTAMP",
            "'2020-01-01 00:00:00'",
            Value::ZeroTimestamp,
        ),
        (
            "t3",
            "TIMESTAMP(3)",
            "'2020-01-01 00:00:00'",
            Value::ZeroTimestamp,
        ),
        ("j", "JSON", "'1'", Value::json("null")),
        ("b1", "BIT(1)", "'1'", Value::bit_string(1, vec![0u8])),
    ];
    for (c, ty, first, zero) in cells {
        let ty = match ty.split_once(" DEFAULT ") {
            Some((ty, d)) => format!("{ty} NOT NULL DEFAULT {d}"),
            None => format!("{ty} NOT NULL"),
        };
        run(&mut e, &format!("CREATE TABLE t_{c} (id INT, {c} {ty})"));
        run(&mut e, &format!("INSERT INTO t_{c} VALUES (1, {first})"));
        let set = format!("UPDATE t_{c} SET {c} = NULL");
        assert_eq!(run(&mut e, &set), 1, "{c}");
        assert_eq!(warned(&mut e), nulls(&[c]));
        assert_eq!(run(&mut e, &set), 0, "{c} again");
        assert_eq!(warned(&mut e), nulls(&[c]));
        let stored = values(&mut e, &format!("SELECT {c} FROM t_{c}"));
        assert_eq!(stored, [[zero]], "{c}");
        let null = values(
            &mut e,
            &format!("SELECT COUNT(*) FROM t_{c} WHERE {c} IS NULL"),
        );
        // where a NOT NULL DATE or DATETIME is compared, its zero is NULL too
        let counted = i64::from(["d", "dt", "d3"].contains(&c));
        assert_eq!(null, [[Value::BigInt(counted)]], "{c}");
        set_mode(&mut e, "STRICT_TRANS_TABLES");
        assert_eq!(refused_null(&mut e, &set), c);
        set_mode(&mut e, "");
    }
}

pub(crate) fn shapes(mode: &str) -> Engine {
    let mut e = mysql(mode);
    run(
        &mut e,
        "CREATE TABLE e (id INT PRIMARY KEY, n INT NOT NULL, u INT NULL, \
         s VARCHAR(7) NOT NULL DEFAULT 'q', nd INT NOT NULL)",
    );
    run(
        &mut e,
        "INSERT INTO e VALUES (1,1,1,'a',1),(2,2,2,'b',2),(3,3,3,'c',3)",
    );
    e
}

#[test]
fn a_set_item_reads_what_the_items_before_it_gave() {
    let mut e = shapes("");
    run(&mut e, "UPDATE e SET n = NULL, s = n, u = n WHERE id = 1");
    assert_eq!(warned(&mut e), nulls(&["n"]));
    run(&mut e, "UPDATE e SET nd = DEFAULT, u = nd WHERE id = 2");
    assert_eq!(
        warned(&mut e),
        [(
            1364,
            String::from("Field 'nd' doesn't have a default value")
        )]
    );
    run(
        &mut e,
        "UPDATE e SET u = 77, nd = u + 1, n = nd + 1 WHERE u = 3",
    );
    let all = "SELECT * FROM e ORDER BY id";
    assert_eq!(
        rows(&mut e, all),
        ["1|0|0|0|1", "2|2|0|b|0", "3|79|77|c|78"]
    );
    // a correlated subquery too, under the table's alias
    run(&mut e, "CREATE TABLE b (k INT, v INT)");
    run(&mut e, "INSERT INTO b VALUES (0, 100), (5, 105), (79, 179)");
    let sub = "(SELECT MAX(v) FROM b WHERE b.k = x.n)";
    run(
        &mut e,
        &format!("UPDATE e AS x SET x.n = 5, x.u = {sub} WHERE x.id = 3"),
    );
    assert_eq!(rows(&mut e, "SELECT n, u FROM e WHERE id = 3"), ["5|105"]);
    // the last assignment of a column stands, each NULL is warned of
    run(
        &mut e,
        "UPDATE e SET n = NULL, n = 7, u = NULL WHERE id = 3",
    );
    assert_eq!(warned(&mut e), nulls(&["n"]));
    assert_eq!(rows(&mut e, "SELECT n, u FROM e WHERE id = 3"), ["7|NULL"]);
    // more than one table keeps reading the old row
    run(&mut e, "CREATE TABLE e2 (id INT PRIMARY KEY, v INT)");
    run(&mut e, "INSERT INTO e2 VALUES (1, NULL), (3, 4)");
    run(
        &mut e,
        "UPDATE e JOIN e2 ON e.id = e2.id SET e.n = e2.v, e.s = e.n",
    );
    assert_eq!(warned(&mut e), nulls(&["n"]));
    assert_eq!(
        rows(&mut e, "SELECT n, s FROM e ORDER BY id"),
        ["0|0", "2|b", "4|7"]
    );
}

#[test]
fn a_postgres_session_reads_the_old_row_and_refuses_the_null() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE t (id int, n int NOT NULL, u int)")
        .unwrap();
    e.execute("INSERT INTO t VALUES (1, 17, 1)").unwrap();
    e.execute("UPDATE t SET n = 5, u = n").unwrap();
    assert_eq!(rows(&mut e, "SELECT n, u FROM t"), ["5|17"]);
    assert_eq!(refused_null(&mut e, "UPDATE t SET n = NULL"), "n");
}

#[test]
fn only_the_rows_a_statement_takes_count() {
    let mut e = shapes("");
    let two = "UPDATE e SET n = NULL ORDER BY id DESC LIMIT 2";
    assert_eq!(run(&mut e, two), 2);
    assert_eq!(warned(&mut e), nulls(&["n", "n"]));
    assert_eq!(run(&mut e, two), 0);
    assert_eq!(warned(&mut e), nulls(&["n", "n"]));
    assert_eq!(run(&mut e, "UPDATE e SET n = NULL WHERE id = 99"), 0);
    assert_eq!(warned(&mut e), []);
    // ORDER BY reads the old row, and its rows are numbered in its order
    run(
        &mut e,
        "UPDATE e SET nd = IF(id = 1, '7x', 8) ORDER BY id DESC",
    );
    let w = warned(&mut e);
    assert!(w.len() == 1 && w[0].1.ends_with("at row 3"), "{w:?}");
    set_mode(&mut e, "STRICT_TRANS_TABLES");
    let past = "UPDATE e SET n = IF(id = 1, NULL, 50) ORDER BY id DESC LIMIT 2";
    assert_eq!(run(&mut e, past), 2);
    assert_eq!(
        rows(&mut e, "SELECT n FROM e ORDER BY id"),
        ["1", "50", "50"]
    );
    assert_eq!(
        run(&mut e, "UPDATE e SET n = IF(id = 3, NULL, 60) LIMIT 2"),
        2
    );
    let all = "SELECT n, s FROM e ORDER BY id";
    assert_eq!(rows(&mut e, all), ["60|a", "60|b", "50|c"]);
    // the whole statement fails, the first item assigned named
    let last = "UPDATE e SET n = IF(id = 3, NULL, 70)";
    assert_eq!(refused_null(&mut e, last), "n");
    assert_eq!(refused_null(&mut e, "UPDATE e SET s = NULL, n = NULL"), "s");
    assert_eq!(refused_null(&mut e, "UPDATE e SET n = NULL, n = 7"), "n");
    assert_eq!(rows(&mut e, all), ["60|a", "60|b", "50|c"]);
    assert_eq!(run(&mut e, "UPDATE IGNORE e SET n = NULL WHERE id = 2"), 1);
    assert_eq!(warned(&mut e), nulls(&["n"]));
    assert_eq!(rows(&mut e, all), ["60|a", "0|b", "50|c"]);
}

#[test]
fn ignore_warns_of_the_assignments_before_the_duplicate() {
    let mut e = mysql("");
    run(
        &mut e,
        "CREATE TABLE un (id INT PRIMARY KEY, n INT NOT NULL UNIQUE)",
    );
    run(&mut e, "INSERT INTO un VALUES (1, 1), (2, 2)");
    assert!(refused(&mut e, "UPDATE un SET n = NULL").contains("uplicate"));
    assert_eq!(rows(&mut e, "SELECT n FROM un ORDER BY id"), ["1", "2"]);
    assert_eq!(run(&mut e, "UPDATE IGNORE un SET n = NULL"), 1);
    let codes: Vec<i32> = warned(&mut e).into_iter().map(|(c, _)| c).collect();
    assert_eq!(codes, [1048, 1048, 1062]);
    assert_eq!(rows(&mut e, "SELECT n FROM un ORDER BY id"), ["0", "2"]);
}

#[test]
fn a_before_trigger_meets_the_null_and_may_repair_it() {
    let mut e = shapes("");
    let seen = "CREATE TRIGGER e_bu BEFORE UPDATE ON e FOR EACH ROW SET NEW.u = NEW.n IS NULL";
    run(&mut e, seen);
    let set = "UPDATE e SET nd = NULL, n = NULL, s = IFNULL(n, 'wasnull') WHERE id = 1";
    assert_eq!(run(&mut e, set), 1);
    // in the order of the table's columns
    assert_eq!(warned(&mut e), nulls(&["n", "nd"]));
    let all = "SELECT * FROM e ORDER BY id";
    assert_eq!(rows(&mut e, all)[0], "1|0|1|wasnull|0");
    run(&mut e, "UPDATE e SET s = NULL, s = 'ok' WHERE id = 1");
    assert_eq!(warned(&mut e), []);
    set_mode(&mut e, "STRICT_TRANS_TABLES");
    let before = rows(&mut e, all);
    assert_eq!(
        refused_null(&mut e, "UPDATE e SET nd = NULL, s = NULL"),
        "s"
    );
    assert_eq!(rows(&mut e, all), before);
    run(&mut e, "DROP TRIGGER e_bu");
    run(
        &mut e,
        "CREATE TRIGGER e_bu BEFORE UPDATE ON e FOR EACH ROW SET NEW.n = IFNULL(NEW.n, 42)",
    );
    for mode in ["STRICT_TRANS_TABLES", ""] {
        set_mode(&mut e, mode);
        run(&mut e, "UPDATE e SET n = 1 WHERE id = 2");
        assert_eq!(run(&mut e, "UPDATE e SET n = NULL WHERE id = 2"), 1);
        assert_eq!(warned(&mut e), []);
        assert_eq!(rows(&mut e, "SELECT n FROM e WHERE id = 2"), ["42"]);
    }
}

#[test]
fn a_null_a_trigger_assigns_is_refused_in_both_modes() {
    let mut e = shapes("");
    let all = "SELECT * FROM e ORDER BY id";
    let before = rows(&mut e, all);
    for body in ["NEW.n = NULL", "NEW.n = NEW.n", "NEW.n = 3, NEW.n = NULL"] {
        let made = format!("CREATE TRIGGER e_bu BEFORE UPDATE ON e FOR EACH ROW SET {body}");
        run(&mut e, &made);
        for mode in ["STRICT_TRANS_TABLES", ""] {
            set_mode(&mut e, mode);
            let set = "UPDATE e SET n = NULL WHERE id = 1";
            assert_eq!(refused_null(&mut e, set), "n", "{body} {mode}");
        }
        assert_eq!(rows(&mut e, all), before);
        run(&mut e, "DROP TRIGGER e_bu");
    }
    run(
        &mut e,
        "CREATE TRIGGER e_bu BEFORE UPDATE ON e FOR EACH ROW SET NEW.n = NULL",
    );
    assert_eq!(refused_null(&mut e, "UPDATE e SET s = 'b'"), "n");
    assert_eq!(rows(&mut e, all), before);
}

#[test]
fn an_auto_timestamp_advances_only_with_a_change() {
    let mut e = mysql("");
    run(
        &mut e,
        "CREATE TABLE c (id INT PRIMARY KEY, n INT NOT NULL, m INT NOT NULL DEFAULT 1, \
         ts TIMESTAMP(3) NOT NULL DEFAULT CURRENT_TIMESTAMP(3) ON UPDATE CURRENT_TIMESTAMP(3), \
         seen VARCHAR(40))",
    );
    on_day(19_001);
    run(&mut e, "INSERT INTO c (id, n) VALUES (1, 17), (2, 0)");
    let days = |e: &mut Engine| -> Vec<i64> {
        (values(e, "SELECT ts FROM c ORDER BY id").into_iter())
            .map(|r| match r[0] {
                Value::Timestamp(t) => t / DAY,
                ref v => panic!("{v:?}"),
            })
            .collect()
    };
    on_day(19_002);
    assert_eq!(run(&mut e, "UPDATE c SET n = NULL"), 1);
    assert_eq!(days(&mut e), [19_002, 19_001]);
    on_day(19_003);
    assert_eq!(run(&mut e, "UPDATE c SET n = n"), 0);
    assert_eq!(days(&mut e), [19_002, 19_001]);
    run(&mut e, "UPDATE c SET n = 4, ts = ts WHERE id = 1");
    assert_eq!(days(&mut e), [19_002, 19_001]);
    // a trigger sees the advanced time, and what it does moves it no more
    let trigger = |e: &mut Engine, body: &str| {
        run(e, "DROP TRIGGER IF EXISTS c_bu");
        let made = "CREATE TRIGGER c_bu BEFORE UPDATE ON c FOR EACH ROW SET";
        run(e, &format!("{made} {body}"));
    };
    trigger(&mut e, "NEW.seen = NEW.ts, NEW.n = OLD.n");
    assert_eq!(run(&mut e, "UPDATE c SET n = 99 WHERE id = 1"), 1);
    assert_eq!(days(&mut e), [19_003, 19_001]);
    let seen = rows(&mut e, "SELECT LEFT(seen, 19) FROM c WHERE id = 1");
    assert_eq!(seen, ["2022-01-11 00:00:00"]);
    on_day(19_004);
    trigger(&mut e, "NEW.m = NEW.m + 1");
    assert_eq!(run(&mut e, "UPDATE c SET n = n WHERE id = 1"), 1);
    assert_eq!(days(&mut e), [19_003, 19_001]);
    // a NULL counts as the 0 it is stored as, held for a trigger or not
    trigger(&mut e, "NEW.n = IFNULL(NEW.n, 0)");
    assert_eq!(run(&mut e, "UPDATE c SET n = NULL WHERE id = 2"), 0);
    assert_eq!(warned(&mut e), []);
    trigger(&mut e, "NEW.m = NEW.m");
    assert_eq!(run(&mut e, "UPDATE c SET n = NULL WHERE id = 2"), 0);
    assert_eq!(warned(&mut e), nulls(&["n"]));
    assert_eq!(days(&mut e), [19_003, 19_001]);
    trigger(&mut e, "NEW.ts = '2001-01-01 00:00:00'");
    run(&mut e, "UPDATE c SET n = 3 WHERE id = 2");
    assert_eq!(days(&mut e), [19_003, 11_323]);
    run(&mut e, "DROP TRIGGER c_bu");
    run(&mut e, "UPDATE c SET ts = NULL WHERE id = 2");
    assert_eq!(warned(&mut e), nulls(&["ts"]));
    let ts = values(&mut e, "SELECT ts FROM c WHERE id = 2");
    assert_eq!(ts, [[Value::ZeroTimestamp]]);
}

#[test]
fn checks_and_generated_columns_read_the_stored_value() {
    let mut e = mysql("");
    run(
        &mut e,
        "CREATE TABLE ck (id INT PRIMARY KEY, n INT NOT NULL, g INT AS (n + 1) STORED, CHECK (n > 0))",
    );
    run(&mut e, "INSERT INTO ck (id, n) VALUES (1, 1)");
    assert!(refused(&mut e, "UPDATE ck SET n = NULL").contains("heck constraint"));
    run(
        &mut e,
        "CREATE TABLE g (n INT NOT NULL, g INT AS (n + 1) STORED NOT NULL)",
    );
    run(&mut e, "INSERT INTO g (n) VALUES (5)");
    let trigger = "CREATE TRIGGER g_bu BEFORE UPDATE ON g FOR EACH ROW BEGIN END";
    for made in [None, Some(trigger)] {
        made.map(|t| run(&mut e, t));
        run(&mut e, "UPDATE g SET n = 5");
        run(&mut e, "UPDATE g SET n = NULL");
        assert_eq!(warned(&mut e), nulls(&["n"]), "{made:?}");
        assert_eq!(rows(&mut e, "SELECT n, g FROM g"), ["0|1"]);
    }
}

#[test]
fn an_upsert_keeps_refusing_the_null() {
    let mut e = shapes("");
    let into = "INSERT INTO e VALUES (1, 9, 9, 'z', 9) ON DUPLICATE KEY UPDATE";
    assert_eq!(refused_null(&mut e, &format!("{into} n = NULL")), "n");
    let all = "SELECT * FROM e ORDER BY id";
    assert_eq!(rows(&mut e, all), ["1|1|1|a|1", "2|2|2|b|2", "3|3|3|c|3"]);
}
