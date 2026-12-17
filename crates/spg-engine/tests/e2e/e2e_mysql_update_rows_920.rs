//! 9.2.0 — a MySQL session's UPDATE, row by row: what each row warns of
//! and in which order, the values `SET c = DEFAULT` gives, a generated
//! column set to DEFAULT, wide BIT columns, and a partition key's UPDATE.
//! Expected answers are MySQL 9.7.4's.

use spg_storage::Value;

use crate::e2e_mysql_update_null_920::{
    DAY, mysql, nulls, on_day, refused_null, rows, run, set_mode, shapes, values, warned,
};

#[test]
fn a_wide_bit_column_stores_zero_at_its_width() {
    let mut e = mysql("");
    for (width, bytes) in [(9, 2), (64, 8)] {
        let table = format!("CREATE TABLE b{width} (b BIT({width}) NOT NULL)");
        run(&mut e, &table);
        let ones = "1".repeat(width);
        run(&mut e, &format!("INSERT INTO b{width} VALUES ('{ones}')"));
        for changed in [1, 0] {
            let set = format!("UPDATE b{width} SET b = NULL");
            assert_eq!(run(&mut e, &set), changed, "{width}");
            assert_eq!(warned(&mut e), nulls(&["b"]));
        }
        let stored = values(&mut e, &format!("SELECT b FROM b{width}"));
        let zero = Value::bit_string(width as u32, vec![0u8; bytes]);
        assert_eq!(stored, [[zero]], "{width}");
    }
}

#[test]
fn a_missing_default_gives_the_implicit_value() {
    let mut e = mysql("");
    let cells: [(&str, &str, Value<'static>); 8] = [
        ("DATE", "'2020-01-01'", Value::ZeroDate),
        ("DATETIME", "'2020-01-01'", Value::ZeroTimestamp),
        ("TIMESTAMP", "'2020-01-01'", Value::ZeroTimestamp),
        ("TIME", "'01:00:00'", Value::Time(0)),
        ("YEAR", "2000", Value::Year(0)),
        ("JSON", "'1'", Value::json("null")),
        ("BINARY(3)", "'abc'", Value::bytes(vec![0, 0, 0])),
        (
            "BIT(9)",
            "'111111111'",
            Value::bit_string(9, vec![0u8, 0u8]),
        ),
    ];
    for (i, (ty, first, zero)) in cells.into_iter().enumerate() {
        let table = format!("CREATE TABLE d{i} (c {ty} NOT NULL)");
        run(&mut e, &table);
        run(&mut e, &format!("INSERT INTO d{i} VALUES ({first})"));
        let set = format!("UPDATE d{i} SET c = DEFAULT");
        assert_eq!(run(&mut e, &set), 1, "{ty}");
        let unset = "Field 'c' doesn't have a default value";
        assert_eq!(warned(&mut e), [(1364, unset.to_string())], "{ty}");
        let stored = values(&mut e, &format!("SELECT c FROM d{i}"));
        assert_eq!(stored, [[zero]], "{ty}");
    }
}

#[test]
fn a_generated_column_set_to_default_changes_nothing() {
    let mut e = mysql("");
    run(
        &mut e,
        "CREATE TABLE g (n INT NOT NULL, g INT AS (n + 1) STORED NOT NULL, \
         ts DATETIME NULL ON UPDATE CURRENT_TIMESTAMP)",
    );
    run(&mut e, "INSERT INTO g (n) VALUES (5)");
    let trigger = "CREATE TRIGGER g_bu BEFORE UPDATE ON g FOR EACH ROW BEGIN END";
    for made in [None, Some(trigger)] {
        made.map(|t| run(&mut e, t));
        for mode in ["", "STRICT_TRANS_TABLES"] {
            set_mode(&mut e, mode);
            let set = "UPDATE g SET g = DEFAULT";
            assert_eq!(run(&mut e, set), 0, "{made:?} {mode}");
            assert_eq!(warned(&mut e), [], "{made:?} {mode}");
            assert_eq!(rows(&mut e, "SELECT n, g, ts FROM g"), ["5|6|NULL"]);
        }
    }
}

#[test]
fn warnings_come_row_by_row_with_a_before_trigger_or_without() {
    let mut e = shapes("");
    let cut = |row: usize| {
        let message = format!("Data truncated for column 'nd' at row {row}");
        (1265, message)
    };
    let null = || nulls(&["n"]).remove(0);
    let trigger = "CREATE TRIGGER e_bu BEFORE UPDATE ON e FOR EACH ROW BEGIN END";
    for made in [None, Some(trigger)] {
        made.map(|t| run(&mut e, t));
        for order in ["", " ORDER BY id DESC"] {
            run(&mut e, &format!("UPDATE e SET nd = '7x', n = NULL{order}"));
            let each = [cut(1), null(), cut(2), null(), cut(3), null()];
            assert_eq!(warned(&mut e), each, "{made:?}{order}");
        }
    }
    // SET's order is the order without a trigger only
    let set = "UPDATE e SET n = NULL, nd = '8x' WHERE id = 1";
    run(&mut e, set);
    assert_eq!(warned(&mut e), [cut(1), null()]);
    run(&mut e, "DROP TRIGGER e_bu");
    run(&mut e, set);
    assert_eq!(warned(&mut e), [null(), cut(1)]);
}

#[test]
fn an_item_after_the_first_still_reads_a_system_column() {
    let mut e = mysql("");
    run(&mut e, "CREATE TABLE c (a INT, b INT)");
    run(&mut e, "INSERT INTO c VALUES (1, 1)");
    let set = "UPDATE c SET a = 5, b = a + (ctid IS NOT NULL)";
    assert_eq!(run(&mut e, set), 1);
    assert_eq!(rows(&mut e, "SELECT a, b FROM c"), ["5|6"]);
}

/// MySQL's own partitioned tables were read for this; SPG's are made from a
/// PostgreSQL session.
#[test]
fn a_partition_key_update_follows_the_same_rules() {
    let mut e = mysql("");
    e.set_mysql_dialect(false);
    for sql in [
        "CREATE TABLE pk (id int NOT NULL, a int NOT NULL, s varchar(9) NOT NULL, \
         d date NOT NULL) PARTITION BY RANGE (id)",
        "CREATE TABLE p0 PARTITION OF pk FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE p1 PARTITION OF pk FOR VALUES FROM (10) TO (100)",
        "INSERT INTO pk VALUES (5, 1, 'x', '2020-01-01'), (50, 2, 'y', '2020-01-01')",
        "UPDATE pk SET id = id + 1, a = id",
    ] {
        e.execute(sql).unwrap();
    }
    let all = "SELECT id, a, s, d FROM pk ORDER BY id, a";
    // PostgreSQL reads the old row in every item
    let old = ["6|5|x|2020-01-01", "51|50|y|2020-01-01"];
    assert_eq!(rows(&mut e, all), old);
    e.set_mysql_dialect(true);
    set_mode(&mut e, "STRICT_TRANS_TABLES");
    assert_eq!(refused_null(&mut e, "UPDATE pk SET a = 1, id = NULL"), "id");
    assert_eq!(rows(&mut e, all), old);
    set_mode(&mut e, "");
    assert_eq!(run(&mut e, "UPDATE pk SET id = id"), 0);
    let set = "UPDATE pk SET id = NULL, a = id, s = NULL, d = NULL";
    assert_eq!(run(&mut e, set), 2);
    assert_eq!(warned(&mut e), nulls(&["id", "s", "d", "id", "s", "d"]));
    let zero = "0|0||0000-00-00";
    assert_eq!(rows(&mut e, all), [zero, zero]);
    assert_eq!(rows(&mut e, "SELECT COUNT(*) FROM p0"), ["2"]);
    let set = "UPDATE pk SET id = id + 60, a = id";
    assert_eq!(run(&mut e, set), 2);
    assert_eq!(rows(&mut e, all), ["60|60||0000-00-00"; 2]);
    assert_eq!(rows(&mut e, "SELECT COUNT(*) FROM p1"), ["2"]);
}

#[test]
fn a_partition_key_update_advances_an_auto_timestamp() {
    let mut e = mysql("");
    e.set_mysql_dialect(false);
    for sql in [
        "CREATE TABLE pt (id int NOT NULL) PARTITION BY RANGE (id)",
        "CREATE TABLE pt0 PARTITION OF pt FOR VALUES FROM (0) TO (100)",
    ] {
        e.execute(sql).unwrap();
    }
    e.set_mysql_dialect(true);
    let added = "ALTER TABLE pt ADD COLUMN ts DATETIME NULL ON UPDATE CURRENT_TIMESTAMP";
    run(&mut e, added);
    run(&mut e, "INSERT INTO pt (id) VALUES (1), (2)");
    on_day(19_002);
    let set = "UPDATE pt SET id = IF(id = 1, 1, 50)";
    assert_eq!(run(&mut e, set), 1);
    let ts = values(&mut e, "SELECT ts FROM pt ORDER BY id");
    assert_eq!(ts, [[Value::Null], [Value::Timestamp(19_002 * DAY)]]);
}
