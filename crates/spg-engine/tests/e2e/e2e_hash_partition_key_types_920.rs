//! 9.2.0 — a HASH partition key of numeric, boolean, float, uuid or char(n):
//! the tables were made and an INSERT then failed with an internal error.
//! Every row lands in the partition PostgreSQL 18.6 puts it in, and a WHERE
//! on the key finds it however the constant is written.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

fn parts(e: &mut Engine, table: &str, columns: &str, key: &str, modulus: u32) {
    let sql = format!("CREATE TABLE {table} ({columns}) PARTITION BY HASH ({key})");
    e.execute(&sql).unwrap();
    for r in 0..modulus {
        let bound = format!("FOR VALUES WITH (MODULUS {modulus}, REMAINDER {r})");
        e.execute(&format!(
            "CREATE TABLE {table}{r} PARTITION OF {table} {bound}"
        ))
        .unwrap();
    }
}

fn placed(e: &mut Engine, table: &str) -> String {
    let m = "string_agg(m::text, ',' ORDER BY m)";
    let sql = format!("SELECT tableoid::regclass, {m} FROM {table} GROUP BY 1 ORDER BY 1");
    run(e, &sql)
}

#[test]
fn rows_land_where_postgresql_puts_them() {
    let mut e = Engine::new();
    parts(&mut e, "hn", "n numeric(12,3), m int", "n", 3);
    parts(&mut e, "hw", "n numeric, m int", "n", 2);
    parts(&mut e, "hb", "b boolean, f float8, m int", "b, f", 2);
    parts(&mut e, "hr", "r real, m int", "r", 2);
    parts(&mut e, "hu", "u uuid, m int", "u", 2);
    parts(&mut e, "hc", "c char(3), t text, m int", "c, t", 2);
    for sql in [
        "INSERT INTO hn VALUES (1,1),(2,2),(1.5,3),(-7,4),(0,5),(1000000,6),(null,7),('12.3456',9)",
        "INSERT INTO hn SELECT g * 10.25, g FROM generate_series(10,20) g",
        "INSERT INTO hw VALUES ('NaN',1),('Infinity',2),\
         (123456789012345678901234567890123456789012345.5,3),(0.000000001,4),(5,5)",
        "INSERT INTO hb VALUES (true,1.5,1),(false,2.5,2),(true,3.5,3),(false,4.5,4),('t',0,5),\
         ('t','-0',6),(null,'NaN',7),(true,null,8),(false,'Infinity',9),(true,1,10)",
        "INSERT INTO hr VALUES (1.1,1),(2.2,2),(3.5,3),(4,4),(5.7,5)",
        "INSERT INTO hu SELECT ('a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a' \
         || lpad(g::text,2,'0'))::uuid, g FROM generate_series(1,9) g",
        "INSERT INTO hu VALUES ('b0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11', 10)",
        "INSERT INTO hc VALUES ('a','a ',1),('ab','a',2),('abc','',3),('b ','b',4),('','c',5),\
         ('d','d',6)",
        "INSERT INTO hc SELECT chr(96+g), chr(97+g), g FROM generate_series(7,14) g",
    ] {
        e.execute(sql).unwrap();
    }
    for (table, want) in [
        (
            "hn",
            "hn0|2,3,7,10,14,17\nhn1|1,6,9,13,16,19,20\nhn2|4,5,11,12,15,18",
        ),
        ("hw", "hw0|1,2,3\nhw1|4,5"),
        ("hb", "hb0|1,2,3,4,7,8,9,10\nhb1|5,6"),
        ("hr", "hr0|1,2,4,5\nhr1|3"),
        ("hu", "hu0|3,4,6,7,8,10\nhu1|1,2,5,9"),
        ("hc", "hc0|2,3,4,7,10,12,13,14\nhc1|1,5,6,8,9,11"),
    ] {
        assert_eq!(placed(&mut e, table), want, "{table}");
    }
}

#[test]
fn a_where_on_the_key_finds_the_row_however_it_is_written() {
    let mut e = Engine::new();
    parts(&mut e, "hn", "n numeric(12,3), m int", "n", 3);
    parts(&mut e, "hb", "b boolean, f float8, m int", "b, f", 2);
    parts(&mut e, "hc", "c char(3), t text, m int", "c, t", 2);
    parts(&mut e, "hi", "k int, m int", "k", 2);
    parts(&mut e, "hf", "n numeric, m int", "n", 8);
    for sql in [
        "INSERT INTO hn VALUES (1,1),(2,2),(1.5,3),('12.3456',9)",
        "INSERT INTO hb VALUES (true,1.5,1),(true,0,5),(true,'-0',6),(true,1,10)",
        "INSERT INTO hc VALUES ('a','a ',1),('d','d',6)",
        "INSERT INTO hi SELECT g, g FROM generate_series(1,6) g",
        "INSERT INTO hi VALUES (7.0,7),('8',8)",
        // all equal to 0.1 as a float8
        "INSERT INTO hf VALUES (0.1,1), (0.1000000000000000055,2), (0.10000000000000000552,3)",
        "CREATE TABLE li (k int) PARTITION BY LIST (k)",
        "CREATE TABLE li1 PARTITION OF li FOR VALUES IN (1, 2)",
        "CREATE TABLE lid PARTITION OF li DEFAULT",
        "INSERT INTO li VALUES (1), (2), (3)",
    ] {
        e.execute(sql).unwrap();
    }
    for (sql, want) in [
        ("SELECT m FROM hn WHERE n = 1", "1"),
        ("SELECT m FROM hn WHERE n = 1.500", "3"),
        ("SELECT m FROM hn WHERE n = '12.346'", "9"),
        ("SELECT m FROM hn WHERE n = 12.3456", ""),
        ("SELECT m FROM hn WHERE n = 1.5::float8", "3"),
        (
            "SELECT m FROM hf WHERE n = 0.1::float8 ORDER BY 1",
            "1\n2\n3",
        ),
        ("SELECT m FROM hb WHERE b = true AND f = 1", "10"),
        (
            "SELECT m FROM hb WHERE b = true AND f = 0 ORDER BY 1",
            "5\n6",
        ),
        ("SELECT m FROM hc WHERE c = 'a' AND t = 'a '", "1"),
        ("SELECT m FROM hc WHERE c = 'd  ' AND t = 'd'", "6"),
        ("SELECT m FROM hi WHERE k = 5.0", "5"),
        ("SELECT m FROM hi WHERE k = '6'", "6"),
        ("SELECT m FROM hi WHERE k = 7::float8", "7"),
        ("SELECT k FROM li WHERE k = 1.0", "1"),
        ("SELECT k FROM li WHERE k = '2'", "2"),
        ("SELECT k FROM li WHERE k = 2::float8", "2"),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
    let plan = run(&mut e, "EXPLAIN (COSTS OFF) SELECT * FROM hn WHERE n = 1.5");
    assert!(plan.starts_with("Seq Scan on hn0 hn"), "{plan}");
}

#[test]
fn an_update_moves_a_row_and_a_partition_takes_only_its_own() {
    let mut e = Engine::new();
    parts(&mut e, "hn", "n numeric(12,3), m int", "n", 3);
    e.execute("INSERT INTO hn VALUES (1,1), (2,2)").unwrap();
    let refused = e.execute("INSERT INTO hn0 VALUES (1,9)").unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("violates partition constraint"),
        "{refused}"
    );
    e.execute("INSERT INTO hn1 VALUES (1,9)").unwrap();
    e.execute("UPDATE hn SET n = 2 WHERE m = 1").unwrap();
    assert_eq!(placed(&mut e, "hn"), "hn0|1,2\nhn1|9");
}

/// A constant another relation's column is compared with leaves the
/// partitions alone, and so does one reference of two to the same table.
#[test]
fn another_relations_column_prunes_nothing() {
    let mut e = Engine::new();
    parts(&mut e, "hn", "n numeric, m int", "n", 3);
    for sql in [
        "INSERT INTO hn SELECT g, g FROM generate_series(1,6) g",
        "CREATE TABLE ln (n numeric, m int) PARTITION BY LIST (n)",
        "CREATE TABLE ln1 PARTITION OF ln FOR VALUES IN (1, 2, 3)",
        "CREATE TABLE ln2 PARTITION OF ln FOR VALUES IN (4, 5, 6)",
        "INSERT INTO ln SELECT * FROM hn",
        "CREATE TABLE rg (n int, m int) PARTITION BY RANGE (n)",
        "CREATE TABLE rg1 PARTITION OF rg FOR VALUES FROM (1) TO (4)",
        "CREATE TABLE rg2 PARTITION OF rg FOR VALUES FROM (4) TO (10)",
        "INSERT INTO rg SELECT * FROM hn",
        "CREATE SCHEMA s9",
        "CREATE TABLE s9.o (n numeric, x int)",
        "INSERT INTO s9.o SELECT * FROM hn",
    ] {
        e.execute(sql).unwrap();
    }
    for (sql, want) in [
        ("SELECT count(*) FROM ln, s9.o WHERE o.n = 2.0", "6"),
        ("SELECT count(*) FROM ln, s9.o WHERE s9.o.n = 2.0", "6"),
        ("SELECT count(*) FROM rg, s9.o WHERE o.n = 2", "6"),
        (
            "SELECT count(*) FROM rg, s9.o WHERE o.n < 3 AND rg.n > 4",
            "4",
        ),
        (
            "SELECT count(*) FROM ln l, s9.o ln WHERE ln.n = 5 AND l.n = 2",
            "1",
        ),
        (
            "SELECT a.m, b.m FROM hn a JOIN hn b ON b.m = a.m + 1 WHERE a.n = 3",
            "3|4",
        ),
        (
            "SELECT a.m, b.m FROM rg a JOIN rg b ON b.m = a.m + 3 WHERE a.n < 3 ORDER BY 1",
            "1|4\n2|5",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
    let plan = run(
        &mut e,
        "EXPLAIN (COSTS OFF) SELECT * FROM ln x WHERE x.n = 5",
    );
    assert!(plan.starts_with("Seq Scan on ln2 x"), "{plan}");
}

/// A LIST bound of a `smallint` or `bigint` key is kept as an INTEGER.
#[test]
fn a_list_key_of_any_integer_type_matches_its_bound() {
    let mut e = Engine::new();
    for ty in ["smallint", "int", "bigint"] {
        for sql in [
            format!("CREATE TABLE l_{ty} (k {ty}) PARTITION BY LIST (k)"),
            format!("CREATE TABLE l1_{ty} PARTITION OF l_{ty} FOR VALUES IN (1, 2)"),
            format!("INSERT INTO l_{ty} VALUES (1), (2::bigint)"),
            format!("INSERT INTO l1_{ty} VALUES (1::smallint)"),
        ] {
            e.execute(&sql).unwrap_or_else(|x| panic!("{sql}: {x}"));
        }
        for k in ["1", "1.0", "'1'", "1::bigint", "1::smallint"] {
            let sql = format!("SELECT count(*) FROM l_{ty} WHERE k = {k}");
            assert_eq!(run(&mut e, &sql), "2", "{sql}");
        }
        let sql = format!("INSERT INTO l_{ty} VALUES (3)");
        assert!(
            run(&mut e, &sql).contains("no partition of relation"),
            "{sql}"
        );
    }
}

/// A constant with a fraction orders against integer bounds without pruning,
/// and an outer join's made-up row has a NULL key no partition holds.
#[test]
fn a_range_parent_keeps_the_partitions_its_where_needs() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE r (k int) PARTITION BY RANGE (k)",
        "CREATE TABLE r1 PARTITION OF r FOR VALUES FROM (1) TO (4)",
        "CREATE TABLE r2 PARTITION OF r FOR VALUES FROM (4) TO (8)",
        "CREATE TABLE rd PARTITION OF r DEFAULT",
        "INSERT INTO r SELECT generate_series(1, 9)",
        "INSERT INTO r VALUES (NULL)",
        "CREATE TABLE o (id int)",
        "INSERT INTO o VALUES (1), (5), (9), (20)",
    ] {
        e.execute(sql).unwrap();
    }
    for (cond, want) in [
        ("k < 4.5", "4"),
        ("k > 4.5", "5"),
        ("k BETWEEN 3.5 AND 5.5", "2"),
        ("k > 4.5::float8", "5"),
        ("4.5 > k", "4"),
        ("k = 4.0", "1"),
        ("k IN (2.0, 5.5)", "1"),
        ("k IS NULL", "1"),
    ] {
        let sql = format!("SELECT count(*) FROM r WHERE {cond}");
        assert_eq!(run(&mut e, &sql), want, "{sql}");
    }
    for (join, want) in [
        ("o LEFT JOIN r ON r.k = o.id", "20"),
        ("r RIGHT JOIN o ON r.k = o.id", "20"),
        (
            "r FULL JOIN o ON r.k = o.id WHERE o.id IS NOT NULL AND r.k IS NULL",
            "20",
        ),
    ] {
        let and = if join.contains("WHERE") {
            ""
        } else {
            "WHERE r.k IS NULL"
        };
        let sql = format!("SELECT string_agg(o.id::text, ',') FROM {join} {and}");
        assert_eq!(run(&mut e, &sql), want, "{sql}");
    }
}

/// Another zone than UTC stands between an instant and a wall time: the
/// partition is the one the stored value belongs in.
#[test]
fn a_key_is_placed_by_the_value_the_sessions_zone_makes_it() {
    let mut e = Engine::new();
    e.execute("SET TimeZone = 'Asia/Tokyo'").unwrap();
    parts(&mut e, "hz", "k timestamptz, m int", "k", 3);
    parts(&mut e, "hw", "k timestamp, m int", "k", 2);
    for sql in [
        "INSERT INTO hz VALUES (date '2024-01-01', 1), (timestamp '2024-01-02 03:04', 2), \
         ('2024-01-03'::date, 3), ('2024-01-04 00:00', 4), \
         (timestamptz '2024-01-05 00:00+00', 5)",
        "INSERT INTO hw VALUES (timestamptz '2024-01-01 00:00+00', 1), (date '2024-01-01', 2), \
         (timestamptz '2024-01-02 00:00+09', 3)",
    ] {
        e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x}"));
    }
    assert_eq!(placed(&mut e, "hz"), "hz0|5\nhz1|3\nhz2|1,2,4");
    assert_eq!(placed(&mut e, "hw"), "hw0|1,3\nhw1|2");
}
