use std::net::TcpStream;

use crate::e2e_table_locks_920::{connect, err_detail, ok, spawn, unique_dir};

fn clustered(s: &mut TcpStream) -> Vec<String> {
    ok(
        s,
        "SELECT relname FROM pg_index JOIN pg_class ON oid = indexrelid
         WHERE indrelid = 'public.t'::regclass AND indisclustered",
    )
}

#[test]
fn alter_table_cluster_selection_tracks_the_index() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    for sql in [
        "CREATE TABLE t (id int PRIMARY KEY, v int)",
        "INSERT INTO t VALUES (3,30), (1,10), (2,20)",
        "CREATE INDEX t_v ON t (v DESC)",
        "CREATE SCHEMA other",
        "CREATE TABLE other.t (v int)",
        "CREATE INDEX t_v ON other.t (v)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(clustered(&mut s), Vec::<String>::new());
    ok(&mut s, "ALTER TABLE t CLUSTER ON t_pkey");
    assert_eq!(clustered(&mut s), ["t_pkey"]);
    ok(&mut s, "BEGIN");
    ok(&mut s, "ALTER TABLE t CLUSTER ON t_v");
    assert_eq!(clustered(&mut s), ["t_v"]);
    ok(&mut s, "ROLLBACK");
    assert_eq!(clustered(&mut s), ["t_pkey"]);
    ok(&mut s, "ALTER TABLE t CLUSTER ON t_v");
    ok(&mut s, "ALTER INDEX t_v RENAME TO t_renamed");
    assert_eq!(clustered(&mut s), ["t_renamed"]);

    child.kill().unwrap();
    child.wait().unwrap();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    assert_eq!(clustered(&mut s), ["t_renamed"], "WAL replay");
    ok(&mut s, "CHECKPOINT");
    child.kill().unwrap();
    child.wait().unwrap();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    assert_eq!(clustered(&mut s), ["t_renamed"], "checkpoint reload");

    ok(&mut s, "ALTER TABLE t SET WITHOUT CLUSTER");
    assert_eq!(clustered(&mut s), Vec::<String>::new());
    ok(&mut s, "ALTER TABLE t CLUSTER ON t_renamed");
    ok(&mut s, "DROP INDEX t_renamed");
    ok(&mut s, "CREATE INDEX t_renamed ON t (v DESC)");
    assert_eq!(clustered(&mut s), Vec::<String>::new());
    assert_eq!(
        ok(&mut s, "SELECT id, v FROM t ORDER BY id"),
        ["1|10", "2|20", "3|30"]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn alter_table_cluster_selection_checks_the_index() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    for sql in [
        "CREATE TABLE t (id int PRIMARY KEY, v int)",
        "CREATE INDEX t_partial ON t (v) WHERE v > 20",
        "CREATE INDEX t_hash ON t USING hash (v)",
        "CREATE TABLE u (v int)",
        "CREATE INDEX u_v ON u (v)",
        "ALTER TABLE t CLUSTER ON t_pkey",
    ] {
        ok(&mut s, sql);
    }
    for (index, error) in [
        (
            "t_missing",
            "42704 index \"t_missing\" for table \"t\" does not exist",
        ),
        ("u_v", "42809 \"u_v\" is not an index for table \"t\""),
        (
            "t_partial",
            "0A000 cannot cluster on partial index \"t_partial\"",
        ),
        (
            "t_hash",
            "0A000 cannot cluster on index \"t_hash\" because access method does not support clustering",
        ),
    ] {
        let sql = format!("ALTER TABLE t CLUSTER ON {index}");
        assert_eq!(err_detail(&mut s, &sql).0, error, "{sql}");
        assert_eq!(clustered(&mut s), ["t_pkey"]);
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn alter_table_cluster_selection_preserves_concurrent_rows_at_commit() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = crate::common::ChildGuard(child);
    let mut reader = connect(&addr);
    let mut writer = connect(&addr);
    ok(&mut reader, "CREATE TABLE t (id int PRIMARY KEY, v int)");
    ok(&mut reader, "INSERT INTO t VALUES (1, 10)");
    for (begin, id, selected) in [
        ("BEGIN", 2, true),
        ("BEGIN ISOLATION LEVEL REPEATABLE READ", 3, false),
    ] {
        ok(&mut reader, begin);
        ok(
            &mut reader,
            if selected {
                "ALTER TABLE t CLUSTER ON t_pkey"
            } else {
                "ALTER TABLE t SET WITHOUT CLUSTER"
            },
        );
        assert_eq!(
            ok(
                &mut writer,
                "SELECT mode FROM pg_locks WHERE relation = 't'::regclass AND granted"
            ),
            ["ShareUpdateExclusiveLock"],
        );
        ok(&mut writer, &format!("INSERT INTO t VALUES ({id}, 20)"));
        ok(&mut reader, "COMMIT");
        assert_eq!(!clustered(&mut writer).is_empty(), selected);
        assert_eq!(ok(&mut writer, "SELECT count(*) FROM t"), [id.to_string()]);
    }
}

#[test]
fn alter_table_cluster_selection_keeps_its_index_when_commit_renumbers_it() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = crate::common::ChildGuard(child);
    let mut a = connect(&addr);
    let mut b = connect(&addr);

    ok(&mut a, "BEGIN");
    ok(&mut a, "CREATE TABLE t (id int PRIMARY KEY)");
    ok(&mut a, "ALTER TABLE t CLUSTER ON t_pkey");
    let before = ok(&mut a, "SELECT 't_pkey'::regclass::oid");
    ok(&mut b, "CREATE TABLE u (id int PRIMARY KEY)");
    ok(&mut a, "COMMIT");

    assert_ne!(ok(&mut b, "SELECT 't_pkey'::regclass::oid"), before);
    assert_eq!(clustered(&mut b), ["t_pkey"]);
}

#[test]
fn alter_table_cluster_selection_handles_indexes_added_or_rebuilt_by_alter_table() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = crate::common::ChildGuard(child);
    let mut s = connect(&addr);
    ok(&mut s, "CREATE TABLE t (id int, name text)");
    ok(
        &mut s,
        "ALTER TABLE t ADD CONSTRAINT t_id_key UNIQUE (id), CLUSTER ON t_id_key",
    );
    assert_eq!(clustered(&mut s), ["t_id_key"]);
    let original = ok(&mut s, "SELECT 't_id_key'::regclass::oid");
    ok(&mut s, "ALTER TABLE t ALTER COLUMN id TYPE bigint");
    assert_ne!(ok(&mut s, "SELECT 't_id_key'::regclass::oid"), original);
    assert_eq!(clustered(&mut s), ["t_id_key"]);
    ok(
        &mut s,
        "ALTER TABLE t CLUSTER ON t_name_key, ADD CONSTRAINT t_name_key UNIQUE (name)",
    );
    assert_eq!(clustered(&mut s), ["t_name_key"]);
}

#[test]
fn alter_table_cluster_selection_replays_legacy_no_ops_without_losing_rows() {
    // 9.1.0 logged CLUSTER ON for both a primary key and a partial index
    let wal = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../xtests/upgrade-fixtures/cluster-index/910-wal/d.wal"
    ));
    let dir = unique_dir();
    std::fs::write(dir.join("d.wal"), wal).unwrap();

    let (child, addr) = spawn(&dir);
    let _guard = crate::common::ChildGuard(child);
    let mut s = connect(&addr);
    assert_eq!(ok(&mut s, "SELECT id FROM t ORDER BY id"), ["1", "2"]);
    assert_eq!(clustered(&mut s), Vec::<String>::new());
}
