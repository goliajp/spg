//! 9.2.0 — the cold rows of a table filed under another column than its
//! primary key's are read once into a map by key, which the statements after
//! share until the cold rows, indexes or columns change. The counts are the
//! cold rows this thread decoded; the answers are PostgreSQL 18.6's for the
//! same rows, all of them hot.

use spg_engine::cost_counters::{cold_key_commit_rows, cold_key_reads};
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

fn duplicate(e: &mut Engine, sql: &str) {
    let err = run(e, sql).expect_err(sql);
    assert!(err.contains("duplicate key"), "{sql}: {err}");
}

/// The cold rows `sql` decoded, and its answer.
fn reads(e: &mut Engine, sql: &str) -> (u64, String) {
    let before = cold_key_reads();
    let out = ok(e, sql);
    (cold_key_reads() - before, out)
}

fn id(n: u32) -> String {
    format!("'00000000-0000-0000-0000-{n:012}'")
}

/// `u (id uuid PRIMARY KEY, seq int, v int)`: rows 1 to 1000 frozen
/// through `u_seq`, rows 1001 to 1010 hot, and no statement since.
fn thousand_cold() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE u (id uuid PRIMARY KEY, seq int, v int)",
        "CREATE INDEX u_seq ON u (seq)",
        "INSERT INTO u SELECT ('00000000-0000-0000-0000-' || lpad(g::text, 12, '0'))::uuid, \
         g, 0 FROM generate_series(1, 1000) g",
        "INSERT INTO u SELECT ('00000000-0000-0000-0000-' || lpad(g::text, 12, '0'))::uuid, \
         g, 0 FROM generate_series(1001, 1010) g",
    ] {
        ok(&mut e, sql);
    }
    e.freeze_oldest_to_cold("u", "u_seq", 1000).unwrap();
    e
}

#[test]
fn a_second_insert_reads_no_cold_row() {
    let mut e = thousand_cold();
    let (first, _) = reads(
        &mut e,
        &format!("INSERT INTO u VALUES ({}, 2001, 0)", id(2001)),
    );
    assert!(first >= 1000, "{first}");
    let (second, _) = reads(
        &mut e,
        &format!("INSERT INTO u VALUES ({}, 2002, 0)", id(2002)),
    );
    assert_eq!(second, 0);
    for _ in 0..2 {
        ok(&mut e, "BEGIN");
        let (n, _) = reads(
            &mut e,
            &format!("INSERT INTO u VALUES ({}, 2003, 0)", id(2003)),
        );
        ok(&mut e, "COMMIT");
        assert_eq!(n, 0, "in a transaction");
        ok(&mut e, &format!("DELETE FROM u WHERE id = {}", id(2003)));
    }
}

#[test]
fn writes_to_hot_rows_read_no_cold_row() {
    let mut e = thousand_cold();
    let update = |n: u32| format!("UPDATE u SET v = v + 1 WHERE id = {}", id(n));
    let delete = |n: u32| format!("DELETE FROM u WHERE id = {}", id(n));
    reads(&mut e, &update(1001));
    assert_eq!(reads(&mut e, &update(1001)), (0, "1".into()));
    assert_eq!(reads(&mut e, &update(1002)), (0, "1".into()));
    assert_eq!(reads(&mut e, &delete(1003)), (0, "1".into()));
    assert_eq!(reads(&mut e, &delete(1004)), (0, "1".into()));
    // a cold row made hot: the map is read again once, by the UPDATE's own
    // check of the key after it made the row hot
    let (again, n) = reads(&mut e, &update(7));
    assert!(again >= 999 && n == "1", "{again} {n}");
    assert_eq!(reads(&mut e, &update(1005)), (0, "1".into()));
    assert_eq!(reads(&mut e, &update(1005)), (0, "1".into()));
    assert_eq!(ok(&mut e, "SELECT count(*), sum(v) FROM u"), "1008|6");
}

/// A freeze changes the cold rows: the first write after it reads them all
/// again, the second none.
#[test]
fn a_freeze_reads_the_cold_rows_again_once() {
    let mut e = thousand_cold();
    let insert = |n: u32| format!("INSERT INTO u VALUES ({}, {n}, 0)", id(n));
    reads(&mut e, &insert(2001));
    e.freeze_oldest_to_cold("u", "u_seq", 5).unwrap();
    assert_eq!(reads(&mut e, &insert(2002)), (1005, "1".into()));
    assert_eq!(reads(&mut e, &insert(2003)), (0, "1".into()));
}

/// Renaming the index the cold rows are filed under changes the map's
/// index once, not on every statement.
#[test]
fn a_renamed_index_reads_the_cold_rows_again_once() {
    let mut e = thousand_cold();
    let insert = |n: u32| format!("INSERT INTO u VALUES ({}, {n}, 0)", id(n));
    reads(&mut e, &insert(2001));
    ok(&mut e, "ALTER INDEX u_seq RENAME TO u_seq2");
    assert_eq!(reads(&mut e, &insert(2002)), (1000, "1".into()));
    assert_eq!(reads(&mut e, &insert(2003)), (0, "1".into()));
}

/// A VACUUM rebuilds the indexes with the cold rows they had, so the map
/// stays. 999 updates stay under the inline autovacuum's 1000 dead rows.
/// The legacy write path leaves nothing to vacuum.
#[cfg(not(feature = "mvcc-inplace-off"))]
#[test]
fn a_vacuum_keeps_the_map() {
    let mut e = thousand_cold();
    let update = format!("UPDATE u SET v = v + 1 WHERE id = {}", id(1001));
    reads(&mut e, &update);
    for _ in 1..999 {
        ok(&mut e, &update);
    }
    assert_eq!(e.vacuum_pass(true).rows_reclaimed, 999);
    ok(&mut e, "VACUUM u");
    assert_eq!(e.vacuum_pass(true).rows_reclaimed, 0);
    assert_eq!(reads(&mut e, &update), (0, "1".into()));
    assert_eq!(ok(&mut e, "SELECT count(*), sum(v) FROM u"), "1010|1000");
}

/// After every row frozen through `u_b` is made hot, a VACUUM leaves `u_b`
/// no longer holding cold rows, and the map made with it is not the one the
/// statements after need: they make a new one once.
#[cfg(not(feature = "mvcc-inplace-off"))]
#[test]
fn a_vacuum_after_an_index_drained_reads_the_cold_rows_again_once() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE u (id uuid PRIMARY KEY, a int, b int, v int)",
        "CREATE INDEX u_a ON u (a)",
        "CREATE INDEX u_b ON u (b)",
        "INSERT INTO u SELECT ('00000000-0000-0000-0000-' || lpad(g::text, 12, '0'))::uuid, \
         g, g, 0 FROM generate_series(1, 1010) g",
    ] {
        ok(&mut e, sql);
    }
    e.freeze_oldest_to_cold("u", "u_a", 500).unwrap();
    e.freeze_oldest_to_cold("u", "u_b", 500).unwrap();
    let insert = |n: u32| format!("INSERT INTO u VALUES ({}, {n}, {n}, 0)", id(n));
    reads(&mut e, &insert(2001));
    let drain = "UPDATE u SET v = 1 WHERE b BETWEEN 501 AND 1000";
    assert_eq!(ok(&mut e, drain), "500");
    assert_eq!(reads(&mut e, &insert(2002)), (0, "1".into()));
    assert_eq!(e.vacuum_pass(true).rows_reclaimed, 500);
    ok(&mut e, "VACUUM u");
    assert_eq!(reads(&mut e, &insert(2003)), (500, "1".into()));
    assert_eq!(reads(&mut e, &insert(2004)), (0, "1".into()));
    duplicate(&mut e, &insert(10));
    duplicate(&mut e, &insert(600));
    assert_eq!(ok(&mut e, "SELECT count(*), sum(v) FROM u"), "1014|500");
}

/// Each change of the cold rows is seen by the next statement.
#[test]
fn the_map_follows_the_cold_rows() {
    let mut e = thousand_cold();
    let insert = |n: u32| format!("INSERT INTO u VALUES ({}, {}, 0)", id(n), n + 5000);
    duplicate(&mut e, &insert(10));
    e.freeze_oldest_to_cold("u", "u_seq", 5).unwrap();
    duplicate(&mut e, &insert(1003));
    // made hot and deleted, so no longer a cold row's key
    assert_eq!(
        ok(&mut e, &format!("UPDATE u SET v = 1 WHERE id = {}", id(20))),
        "1"
    );
    assert_eq!(
        ok(&mut e, &format!("DELETE FROM u WHERE id = {}", id(20))),
        "1"
    );
    assert_eq!(ok(&mut e, &insert(20)), "1");
    duplicate(&mut e, &insert(21));
    ok(&mut e, "COMPACT COLD SEGMENTS");
    duplicate(&mut e, &insert(22));
    duplicate(&mut e, &insert(1004));
    ok(&mut e, "TRUNCATE u");
    assert_eq!(ok(&mut e, &insert(22)), "1");
    assert_eq!(ok(&mut e, "SELECT count(*) FROM u"), "1");
}

/// A transaction's promotion or deletion of a cold row is its own: the
/// map the others read still has both rows, and so does the table after
/// both roll back.
#[test]
fn promotions_in_transactions_leave_the_shared_map() {
    let mut e = thousand_cold();
    let (a, b) = (e.alloc_tx_id(), e.alloc_tx_id());
    for (tx, sql) in [
        (a, "BEGIN".to_string()),
        (a, format!("UPDATE u SET v = 1 WHERE id = {}", id(30))),
        (a, format!("INSERT INTO u VALUES ({}, 3000, 0)", id(3000))),
        (b, "BEGIN".to_string()),
        (b, format!("DELETE FROM u WHERE id = {}", id(31))),
    ] {
        e.execute_in(&sql, tx)
            .unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    let insert = |n: u32| format!("INSERT INTO u VALUES ({}, {}, 0)", id(n), n + 5000);
    duplicate(&mut e, &insert(30));
    duplicate(&mut e, &insert(31));
    e.execute_in("ROLLBACK", a).unwrap();
    e.execute_in("ROLLBACK", b).unwrap();
    duplicate(&mut e, &insert(30));
    duplicate(&mut e, &insert(31));
    assert_eq!(ok(&mut e, "SELECT count(*), sum(v) FROM u"), "1010|0");
}

const U: &[&str] = &[
    "CREATE TABLE u (id uuid PRIMARY KEY, seq int, v int)",
    "CREATE INDEX u_seq ON u (seq)",
    "INSERT INTO u VALUES ('00000000-0000-0000-0000-000000000001', 5, 0), \
     ('00000000-0000-0000-0000-000000000002', 6, 0), \
     ('00000000-0000-0000-0000-000000000003', 7, 0)",
];

fn frozen_u() -> Engine {
    let mut e = Engine::new();
    for sql in U {
        ok(&mut e, sql);
    }
    e.freeze_oldest_to_cold("u", "u_seq", 2).unwrap();
    // the map, made before the changes below
    duplicate(&mut e, &format!("INSERT INTO u VALUES ({}, 9, 9)", id(1)));
    e
}

/// A renamed index, and a new one under the old name, are not the index
/// the map was made from.
#[test]
fn a_renamed_index_and_its_old_name() {
    let mut e = frozen_u();
    ok(&mut e, "ALTER INDEX u_seq RENAME TO u_seq2");
    ok(&mut e, "CREATE INDEX u_seq ON u (v)");
    assert_eq!(
        ok(&mut e, &format!("UPDATE u SET v = 1 WHERE id = {}", id(1))),
        "1"
    );
    let upsert = format!(
        "INSERT INTO u VALUES ({}, 9, 9) ON CONFLICT (id) DO UPDATE SET v = 2",
        id(2)
    );
    assert_eq!(ok(&mut e, &upsert), "1");
    let rows = "SELECT string_agg(right(id::text, 1) || ':' || seq || ':' || v, ' ' ORDER BY id) \
                FROM u";
    assert_eq!(ok(&mut e, rows), "1:5:1 2:6:2 3:7:0");
}

/// The primary key moved to the column the cold rows are filed under.
#[test]
fn a_key_moved_to_another_column() {
    let mut e = frozen_u();
    ok(&mut e, "ALTER TABLE u DROP CONSTRAINT u_pkey");
    ok(&mut e, "ALTER TABLE u ADD PRIMARY KEY (seq)");
    duplicate(&mut e, &format!("INSERT INTO u VALUES ({}, 5, 9)", id(8)));
    let rows = "SELECT string_agg(right(id::text, 1) || ':' || seq, ' ' ORDER BY seq) FROM u";
    assert_eq!(ok(&mut e, rows), "1:5 2:6 3:7");
}

/// COMMIT checks the rows its transaction wrote against the cold rows, not
/// every row of the table.
#[test]
fn commit_checks_only_its_own_rows() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE d (id int PRIMARY KEY DEFERRABLE INITIALLY DEFERRED, v int)",
        "INSERT INTO d SELECT g, 0 FROM generate_series(1, 5) g",
    ] {
        ok(&mut e, sql);
    }
    e.freeze_oldest_to_cold("d", "d_pkey", 5).unwrap();
    ok(
        &mut e,
        "INSERT INTO d SELECT g, 0 FROM generate_series(6, 10005) g",
    );
    ok(&mut e, "BEGIN");
    ok(&mut e, "INSERT INTO d VALUES (20000, 0)");
    let before = cold_key_commit_rows();
    ok(&mut e, "COMMIT");
    assert_eq!(cold_key_commit_rows() - before, 1);
    ok(&mut e, "BEGIN");
    ok(&mut e, "INSERT INTO d VALUES (3, 0)");
    duplicate(&mut e, "COMMIT");
    assert_eq!(ok(&mut e, "SELECT count(*) FROM d"), "10006");
}
