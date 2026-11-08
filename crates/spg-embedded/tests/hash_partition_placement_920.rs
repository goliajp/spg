//! 9.2.0 — a HASH-partitioned table places each row where PostgreSQL 18.6
//! does: every key column's extended hash under the partition seed,
//! combined in key order, NULLs left out. SPG hashed the first key column
//! with FNV-1a, so rows landed in other partitions, and rows a PostgreSQL
//! dump wrote into the partitions PostgreSQL chose were missed by a lookup
//! on the key (`where a = 5` answered no rows). Placements are PostgreSQL
//! 18.6's.

use spg_embedded::Database;
use spg_storage::Value;

fn text(v: &Value<'_>) -> String {
    match v {
        Value::Text(s) => s.to_string(),
        Value::BigInt(n) => n.to_string(),
        other => format!("{other:?}"),
    }
}

fn placement(db: &mut Database, table: &str, item: &str) -> Vec<String> {
    let sql = format!(
        "SELECT tableoid::regclass::text, string_agg({item}, ',' ORDER BY {item}) \
         FROM {table} GROUP BY 1 ORDER BY 1"
    );
    let rows = db.query(&sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    rows.iter()
        .map(|r| format!("{}|{}", text(&r[0]), text(&r[1])))
        .collect()
}

fn hash_table(db: &mut Database, name: &str, cols: &str, key: &str, modulus: u32) {
    db.execute(&format!(
        "CREATE TABLE {name} ({cols}) PARTITION BY HASH ({key})"
    ))
    .unwrap();
    for r in 0..modulus {
        db.execute(&format!(
            "CREATE TABLE {name}{r} PARTITION OF {name} FOR VALUES WITH (MODULUS {modulus}, REMAINDER {r})"
        ))
        .unwrap();
    }
}

#[test]
fn rows_are_placed_where_postgresql_places_them() {
    let mut db = Database::open_in_memory();
    db.execute("SET timezone = 'Asia/Tokyo'").unwrap();
    hash_table(&mut db, "zh", "a int, b text", "a", 3);
    db.execute("INSERT INTO zh SELECT g, 'x' || g FROM generate_series(1, 9) g")
        .unwrap();
    hash_table(&mut db, "zm", "a int, b text", "a, b", 2);
    db.execute(
        "INSERT INTO zm VALUES (1, 'a'), (1, 'b'), (2, 'a'), (2, 'b'), (3, null), (null, 'c'), (null, null)",
    )
    .unwrap();
    hash_table(&mut db, "zd", "d date, t timestamptz", "d, t", 2);
    db.execute(
        "INSERT INTO zd VALUES ('2024-01-01', '2024-01-01 00:00'), ('2024-01-02', '2024-01-02 09:00'), \
         ('2000-01-01', '2000-01-01 00:00+00'), ('1999-12-31', '1999-12-31 23:59:59.5')",
    )
    .unwrap();
    hash_table(&mut db, "zs", "s text", "s", 2);
    db.execute("INSERT INTO zs VALUES ('a'), ('b'), ('c'), ('d'), ('hello'), ('日本語')")
        .unwrap();
    assert_eq!(
        placement(&mut db, "zh", "a::text"),
        ["zh0|2,4,6,8", "zh1|3,7", "zh2|1,5,9"]
    );
    assert_eq!(
        placement(&mut db, "zm", "coalesce(a::text, 'N') || coalesce(b, 'N')"),
        ["zm0|2a,2b,NN,Nc", "zm1|1a,1b,3N"]
    );
    assert_eq!(
        placement(&mut db, "zd", "d::text"),
        ["zd0|1999-12-31,2024-01-02", "zd1|2000-01-01,2024-01-01"]
    );
    assert_eq!(placement(&mut db, "zs", "s"), ["zs0|a,b,c,d,hello,日本語"]);
}

#[test]
fn rows_a_postgresql_dump_writes_into_its_partitions_are_found_by_key() {
    let mut db = Database::open_in_memory();
    hash_table(&mut db, "zr", "a int", "a", 3);
    hash_table(&mut db, "zm", "a int, b text", "a, b", 2);
    for sql in [
        "INSERT INTO zr0 VALUES (2), (4), (6), (8)",
        "INSERT INTO zr1 VALUES (3), (7)",
        "INSERT INTO zr2 VALUES (1), (5), (9)",
        "INSERT INTO zm0 VALUES (2, 'a'), (2, 'b')",
        "INSERT INTO zm1 VALUES (1, 'a'), (1, 'b')",
    ] {
        db.execute(sql).unwrap();
    }
    for v in 1..=9 {
        let rows = db
            .query(&format!("SELECT a FROM zr WHERE a = {v}"))
            .unwrap();
        assert_eq!(rows.len(), 1, "a = {v}");
    }
    for (a, b) in [(1, "a"), (1, "b"), (2, "a"), (2, "b")] {
        let rows = db
            .query(&format!("SELECT a FROM zm WHERE a = {a} AND b = '{b}'"))
            .unwrap();
        assert_eq!(rows.len(), 1, "({a}, {b})");
    }
}

/// ATTACH checks the table's rows against the partition by the same hash.
#[test]
fn attach_checks_existing_rows_by_postgresqls_hash() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE TABLE zq (a int) PARTITION BY HASH (a)")
        .unwrap();
    db.execute("CREATE TABLE za (a int)").unwrap();
    db.execute("INSERT INTO za VALUES (1), (2)").unwrap();
    db.execute("ALTER TABLE zq ATTACH PARTITION za FOR VALUES WITH (MODULUS 2, REMAINDER 0)")
        .unwrap();
    db.execute("CREATE TABLE zb (a int)").unwrap();
    db.execute("INSERT INTO zb VALUES (1), (3)").unwrap();
    let err = db
        .execute("ALTER TABLE zq ATTACH PARTITION zb FOR VALUES WITH (MODULUS 2, REMAINDER 1)")
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("partition constraint of relation \"zb\" is violated by some row"),
        "{err}"
    );
}
