//! 9.2.0 — a row is as present in the cold tier as in the hot one, from the
//! moment it is frozen. The cursor reads and ON CONFLICT answers below are
//! PostgreSQL 18.6's, the INSERT IGNORE ones MySQL 9.7's.

use spg_engine::{Engine, QueryResult};

fn run(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => {
            let cell = |v: &spg_storage::Value<'_>| spg_engine::eval::value_to_text(v);
            let row =
                |r: &spg_storage::Row<'_>| r.values.iter().map(cell).collect::<Vec<_>>().join("|");
            rows.iter().map(row).collect::<Vec<_>>().join(" ")
        }
        Ok(QueryResult::CommandOk { affected, .. }) => affected.to_string(),
        other => panic!("{sql}: {other:?}"),
    }
}

/// A cursor over a partitioned table reads the cold rows of its partitions,
/// also with more tables than one to read.
#[test]
fn a_cursor_reads_the_cold_rows_of_a_partition() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE m (id int PRIMARY KEY, v int) PARTITION BY RANGE (id)",
        "CREATE TABLE m1 PARTITION OF m FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE m2 PARTITION OF m FOR VALUES FROM (10) TO (20)",
        "INSERT INTO m VALUES (1, 1), (2, 2), (3, 3), (11, 11)",
    ] {
        run(&mut e, sql);
    }
    e.freeze_oldest_to_cold("m1", "m1_pkey", 2).unwrap();
    assert_eq!(run(&mut e, "SELECT count(*) FROM m"), "4");
    for sql in ["BEGIN", "DECLARE k CURSOR FOR SELECT id FROM m"] {
        run(&mut e, sql);
    }
    let fetched = run(&mut e, "FETCH ALL FROM k");
    let mut ids: Vec<i32> = fetched.split(' ').map(|id| id.parse().unwrap()).collect();
    ids.sort_unstable();
    assert_eq!(ids, [1, 2, 3, 11]);
}

#[test]
fn a_conflict_with_a_cold_row_is_seen_through_every_unique_index() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE t (id int PRIMARY KEY, a text, b text)",
        "INSERT INTO t VALUES (1, 'x', 'p'), (2, 'y', 'q'), (3, 'z', 'r')",
        "CREATE UNIQUE INDEX t_lower ON t (lower(a))",
        "CREATE UNIQUE INDEX t_part ON t (b) WHERE id < 5",
    ] {
        run(&mut e, sql);
    }
    e.freeze_oldest_to_cold("t", "t_pkey", 2).unwrap();
    for sql in [
        "INSERT INTO t VALUES (4, 'X', 's') ON CONFLICT (lower(a)) DO NOTHING",
        "INSERT INTO t VALUES (4, 'w', 'q') ON CONFLICT (b) WHERE id < 5 DO NOTHING",
        "INSERT INTO t VALUES (2, 'w', 's') ON CONFLICT (id) DO NOTHING",
    ] {
        assert_eq!(run(&mut e, sql), "0", "{sql}");
    }
    assert_eq!(run(&mut e, "SELECT count(*) FROM t"), "3");
}

#[test]
fn insert_ignore_skips_the_keys_of_cold_rows() {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "CREATE TABLE t (id int PRIMARY KEY, a varchar(9), UNIQUE (a))",
        "INSERT INTO t VALUES (1, 'x'), (2, 'y'), (3, 'z')",
    ] {
        run(&mut e, sql);
    }
    e.freeze_oldest_to_cold("t", "t_pkey", 2).unwrap();
    for sql in [
        "INSERT IGNORE INTO t VALUES (1, 'w')",
        "INSERT IGNORE INTO t VALUES (4, 'Y')",
    ] {
        assert_eq!(run(&mut e, sql), "0", "{sql}");
    }
    assert_eq!(run(&mut e, "SELECT count(*) FROM t"), "3");
}

/// Each write in a transaction of its own, with a row another one commits
/// before its next statement and one before its COMMIT.
#[test]
fn a_commit_in_between_does_not_bring_a_cold_row_back() {
    for (n, (write, want)) in [
        (
            "UPDATE t SET a = 'new' WHERE id = 1",
            "1:new 2:y 3:z 8:o 9:o",
        ),
        (
            "UPDATE t SET a = 'new' WHERE a = 'x'",
            "1:new 2:y 3:z 8:o 9:o",
        ),
        ("DELETE FROM t WHERE id = 1", "2:y 3:z 8:o 9:o"),
        ("SELECT f()", "1:new 2:y 3:z 8:o 9:o"),
        ("SELECT g()", "1:new 2:y 3:z 8:o 9:o"),
        (
            "INSERT INTO t VALUES (1, 'n') ON CONFLICT (id) DO UPDATE SET a = 'new'",
            "1:new 2:y 3:z 8:o 9:o",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let mut e = Engine::new();
        run(&mut e, "CREATE TABLE t (id int PRIMARY KEY, a text)");
        run(&mut e, "INSERT INTO t VALUES (1, 'x'), (2, 'y'), (3, 'z')");
        let functions = [
            ("f", "UPDATE t SET a = 'new' WHERE id = 1"),
            (
                "g",
                "INSERT INTO t VALUES (1, 'n') ON CONFLICT (id) DO UPDATE SET a = 'new'",
            ),
        ];
        for (name, body) in functions {
            let language = format!("LANGUAGE sql AS $$ {body} $$");
            run(
                &mut e,
                &format!("CREATE FUNCTION {name}() RETURNS void {language}"),
            );
        }
        e.freeze_oldest_to_cold("t", "t_pkey", 2).unwrap();
        let tx = e.alloc_tx_id();
        let mut other = 8;
        for sql in ["BEGIN", write, "SELECT 1", "COMMIT"] {
            e.execute_in(sql, tx).unwrap();
            if sql == write || sql == "SELECT 1" {
                let insert = format!("INSERT INTO t VALUES ({other}, 'o')");
                e.execute_in(&insert, spg_engine::IMPLICIT_TX).unwrap();
                other += 1;
            }
        }
        let rows = "SELECT string_agg(id || ':' || a, ' ' ORDER BY id) FROM t";
        assert_eq!(run(&mut e, rows), want, "{n}: {write}");
        assert_eq!(
            run(&mut e, "SELECT count(*) FROM t"),
            want.split(' ').count().to_string()
        );
    }
}
