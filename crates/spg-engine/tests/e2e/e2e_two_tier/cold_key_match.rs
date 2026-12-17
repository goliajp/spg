//! 9.2.0 — a write naming the primary key of a cold row filed under another
//! column finds it through the table's map where the key it probes with is
//! the one the map holds, and through its WHERE everywhere else. The counts
//! are PostgreSQL 18.6's, or MySQL 9.7's in a MySQL session, for the same
//! rows, all of them hot.

use spg_engine::{Engine, QueryResult};

fn run(e: &mut Engine, sql: &str) -> Result<String, String> {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => {
            let cell = |v: &spg_storage::Value<'_>| spg_engine::eval::value_to_text(v);
            let row =
                |r: &spg_storage::Row<'_>| r.values.iter().map(cell).collect::<Vec<_>>().join("|");
            Ok(rows.iter().map(row).collect::<Vec<_>>().join(" "))
        }
        Ok(QueryResult::CommandOk { affected, .. }) => Ok(affected.to_string()),
        Ok(other) => panic!("{sql}: {other:?}"),
        Err(e) => Err(e.to_string()),
    }
}

fn ok(e: &mut Engine, sql: &str) -> String {
    run(e, sql).unwrap_or_else(|err| panic!("{sql}: {err}"))
}

/// `table (id <ty> PRIMARY KEY, seq int, v int)` with `rows`, all frozen
/// through the index on `seq`.
fn frozen(e: &mut Engine, table: &str, ty: &str, rows: &[&str]) {
    ok(
        e,
        &format!("CREATE TABLE {table} (id {ty} PRIMARY KEY, seq int, v int)"),
    );
    ok(e, &format!("CREATE INDEX {table}_seq ON {table} (seq)"));
    for (n, id) in rows.iter().enumerate() {
        ok(
            e,
            &format!("INSERT INTO {table} VALUES ({id}, {}, 0)", n + 1),
        );
    }
    let index = format!("{table}_seq");
    e.freeze_oldest_to_cold(table, &index, rows.len()).unwrap();
}

fn mysql() -> Engine {
    let mut e = Engine::new();
    e.set_mysql_dialect(true);
    e
}

#[test]
fn a_mysql_key_compared_without_case() {
    let mut e = mysql();
    frozen(&mut e, "t", "varchar(8)", &["'abc'"]);
    assert_eq!(ok(&mut e, "UPDATE t SET v = 9 WHERE id = 'ABC'"), "1");
    assert_eq!(ok(&mut e, "SELECT id, v FROM t"), "abc|9");
}

#[test]
fn a_composite_key_pinned_in_either_order() {
    let mut e = Engine::new();
    ok(
        &mut e,
        "CREATE TABLE c (a int, b int, seq int, v int, PRIMARY KEY (a, b))",
    );
    ok(&mut e, "CREATE INDEX c_seq ON c (seq)");
    ok(&mut e, "INSERT INTO c VALUES (1, 1, 1, 0), (1, 2, 2, 0)");
    e.freeze_oldest_to_cold("c", "c_seq", 2).unwrap();
    assert_eq!(ok(&mut e, "UPDATE c SET v = 9 WHERE a = 1 AND b = 2"), "1");
    assert_eq!(ok(&mut e, "UPDATE c SET v = 8 WHERE b = 1 AND a = 1"), "1");
    let rows = "SELECT string_agg(a || ':' || b || ':' || v, ' ' ORDER BY a, b) FROM c";
    assert_eq!(ok(&mut e, rows), "1:1:8 1:2:9");
}

/// An integer constant finds a bigint, a smallint and a numeric key.
#[test]
fn integer_constants_find_every_numeric_key() {
    for ty in ["bigint", "smallint", "numeric(10,2)"] {
        let mut e = Engine::new();
        frozen(&mut e, "k", ty, &["5", "6"]);
        let met = ok(&mut e, "UPDATE k SET v = 9 WHERE id = 5 AND v > 3");
        assert_eq!(met, "0", "{ty}");
        assert_eq!(ok(&mut e, "UPDATE k SET v = 9 WHERE id = 5"), "1", "{ty}");
        assert_eq!(ok(&mut e, "DELETE FROM k WHERE id = 6"), "1", "{ty}");
        assert_eq!(ok(&mut e, "SELECT v FROM k"), "9", "{ty}");
    }
}

/// A key under a locale collation is found by its WHERE: an index seek
/// probes it with a sort key, and the map holds the text.
#[test]
fn a_key_under_a_locale_collation() {
    let mut e = Engine::new();
    frozen(
        &mut e,
        "t",
        "text COLLATE \"en_US.utf8\"",
        &["'abc'", "'abd'"],
    );
    assert_eq!(ok(&mut e, "UPDATE t SET v = 9 WHERE id = 'abc'"), "1");
    assert_eq!(ok(&mut e, "DELETE FROM t WHERE id = 'abd'"), "1");
    assert_eq!(ok(&mut e, "SELECT id, v FROM t"), "abc|9");
}

/// MySQL compares a text key to a number as numbers, and under a PAD SPACE
/// collation without its trailing spaces: neither is a lookup by bytes.
#[test]
fn mysql_keys_compared_as_numbers_and_padded() {
    let mut e = mysql();
    for table in ["ti", "tp"] {
        ok(
            &mut e,
            &format!(
                "CREATE TABLE {table} (id varchar(8) COLLATE utf8mb4_bin PRIMARY KEY, \
                 seq int, v int)"
            ),
        );
        ok(
            &mut e,
            &format!("CREATE INDEX {table}_seq ON {table} (seq)"),
        );
    }
    ok(&mut e, "INSERT INTO ti VALUES ('123', 1, 0), ('124', 2, 0)");
    ok(&mut e, "INSERT INTO tp VALUES ('abc', 1, 0), ('abd', 2, 0)");
    e.freeze_oldest_to_cold("ti", "ti_seq", 2).unwrap();
    e.freeze_oldest_to_cold("tp", "tp_seq", 2).unwrap();
    assert_eq!(ok(&mut e, "DELETE FROM ti WHERE id = 123"), "1");
    assert_eq!(ok(&mut e, "SELECT id FROM ti ORDER BY id"), "124");
    assert_eq!(ok(&mut e, "DELETE FROM tp WHERE id = 'abc '"), "1");
    assert_eq!(ok(&mut e, "SELECT id FROM tp ORDER BY id"), "abd");
}

/// A NO PAD byte-order key compared to a number is compared as numbers
/// too, which a lookup of the number's key does not do.
#[test]
fn a_mysql_byte_order_key_compared_as_a_number() {
    let mut e = mysql();
    let ty = "varchar(8) COLLATE utf8mb4_0900_bin";
    frozen(&mut e, "tn", ty, &["'123'", "'124'"]);
    assert_eq!(ok(&mut e, "DELETE FROM tn WHERE id = 123"), "1");
    assert_eq!(ok(&mut e, "SELECT id FROM tn ORDER BY id"), "124");
}

/// A bigint key compared to a string beyond 2^53 is compared exactly, as
/// the index seek of a hot row compares it, not as a double.
#[test]
fn a_bigint_key_beyond_two_to_the_53() {
    let mut e = mysql();
    frozen(&mut e, "b", "bigint", &["9007199254740993"]);
    let gone = "DELETE FROM b WHERE id = '9007199254740992'";
    assert_eq!(ok(&mut e, gone), "0");
    assert_eq!(ok(&mut e, "SELECT id FROM b"), "9007199254740993");
}

/// A timestamp key is not one the map is read for: its WHERE finds it.
#[test]
fn a_timestamp_key_takes_the_where() {
    let mut e = Engine::new();
    let rows = ["'2020-01-01 00:00'", "'2020-01-02 00:00'"];
    frozen(&mut e, "s", "timestamp", &rows);
    let one = "UPDATE s SET v = 9 WHERE id = TIMESTAMP '2020-01-01 00:00'";
    assert_eq!(ok(&mut e, one), "1");
    assert_eq!(ok(&mut e, "SELECT sum(v) FROM s"), "9");
}
