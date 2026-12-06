//! WITH d AS (DML ... RETURNING ...) SELECT ... — writable-CTE
//! outer SELECT routed through the transactional temp machinery.

use crate::e2e_engine_handles_920::{cells, root, write, write_in};
use spg_engine::{Engine, QueryResult};

fn rows(e: &mut Engine, sql: &str) -> Vec<Vec<spg_storage::Value<'static>>> {
    let r = e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
    let QueryResult::Rows { rows, .. } = r else {
        panic!("expected Rows");
    };
    rows.iter().map(|row| row.values.clone()).collect()
}

fn as_i64(v: &spg_storage::Value<'_>) -> i64 {
    match v {
        spg_storage::Value::Int(n) => i64::from(*n),
        spg_storage::Value::BigInt(n) => *n,
        other => panic!("expected integer, got {other:?}"),
    }
}

#[test]
fn delete_returning_feeds_outer_select() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE q (id INT PRIMARY KEY, v INT)")
        .unwrap();
    e.execute("INSERT INTO q VALUES (1, 10), (2, 20), (3, 30)")
        .unwrap();
    // The moved rows surface through the CTE; the delete lands.
    let got = rows(
        &mut e,
        "WITH moved AS (DELETE FROM q WHERE v > 15 RETURNING id, v) \
         SELECT id, v FROM moved ORDER BY id",
    );
    assert_eq!(got.len(), 2);
    assert_eq!(as_i64(&got[0][0]), 2);
    assert_eq!(as_i64(&got[1][1]), 30);
    let left = rows(&mut e, "SELECT id FROM q");
    assert_eq!(left.len(), 1);
    assert_eq!(as_i64(&left[0][0]), 1);
}

#[test]
fn update_returning_aggregated_by_outer() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE u2 (id INT PRIMARY KEY, v INT)")
        .unwrap();
    e.execute("INSERT INTO u2 VALUES (1, 1), (2, 2)").unwrap();
    let got = rows(
        &mut e,
        "WITH bumped AS (UPDATE u2 SET v = v * 10 RETURNING v) \
         SELECT sum(v) FROM bumped",
    );
    let total = match &got[0][0] {
        spg_storage::Value::Int(n) => i64::from(*n),
        spg_storage::Value::BigInt(n) => *n,
        spg_storage::Value::Float(f) => *f as i64,
        other => panic!("expected number, got {other:?}"),
    };
    assert_eq!(total, 30);
    // Writes landed on the base table.
    let base = rows(&mut e, "SELECT v FROM u2 ORDER BY id");
    assert_eq!(as_i64(&base[1][0]), 20);
}

#[test]
fn a_locking_cte_skips_a_held_job_without_hiding_it_from_sibling_reads() {
    let mut r = root();
    let mut a = r.connect();
    let mut b = r.connect();
    write(&mut a, "CREATE TABLE jobs (id int PRIMARY KEY, taken int)");
    write(&mut a, "INSERT INTO jobs VALUES (1, 0), (2, 0), (3, 0)");
    write(&mut a, "CREATE ROLE worker");
    write(&mut a, "GRANT SELECT, UPDATE (taken) ON jobs TO worker");
    write(&mut a, "ALTER TABLE jobs ENABLE ROW LEVEL SECURITY");
    write(
        &mut a,
        "CREATE POLICY queue_worker ON jobs USING (id > 0) WITH CHECK (id > 0)",
    );
    let ta = a.alloc_tx_id();
    write_in(&mut a, ta, "BEGIN").unwrap();
    write_in(&mut a, ta, "SELECT id FROM jobs WHERE id = 1 FOR UPDATE").unwrap();

    let tb = b.alloc_tx_id();
    write_in(&mut b, tb, "BEGIN").unwrap();
    write_in(&mut b, tb, "SET ROLE worker").unwrap();
    let got = write_in(
        &mut b,
        tb,
        "WITH picked AS (SELECT id FROM jobs ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED), \
              observed AS (SELECT min(id) AS first_id FROM jobs) \
         UPDATE jobs SET taken = observed.first_id FROM picked, observed \
         WHERE jobs.id = picked.id RETURNING jobs.id",
    );
    let QueryResult::Rows { rows, .. } = got.unwrap() else {
        panic!("expected rows");
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(as_i64(&rows[0].values[0]), 2);
    write_in(&mut b, tb, "COMMIT").unwrap();
    write_in(&mut a, ta, "ROLLBACK").unwrap();
    assert_eq!(
        cells(&mut a, "SELECT id, taken FROM jobs ORDER BY id"),
        "1:0,2:1,3:0"
    );
}
