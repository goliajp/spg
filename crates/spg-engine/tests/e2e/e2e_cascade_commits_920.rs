//! 9.2.0 — what a foreign key's action writes in the child table is kept
//! when another transaction committed rows there meanwhile, and a row two
//! REPEATABLE READ transactions change fails the later one, as on PG 18.6.

use spg_engine::{Engine, EngineError, QueryResult, TxId};

const AUTO: TxId = TxId(0);
const A: TxId = TxId(41);
const B: TxId = TxId(42);

fn run(e: &mut Engine, sql: &str, tx: TxId) {
    e.execute_in(sql, tx)
        .unwrap_or_else(|err| panic!("{sql}: {err}"));
}

fn rows(e: &mut Engine, sql: &str) -> String {
    match e
        .execute_in(sql, AUTO)
        .unwrap_or_else(|err| panic!("{sql}: {err}"))
    {
        QueryResult::Rows { rows, .. } => (rows.iter())
            .map(|r| {
                let cells: Vec<String> = r
                    .values
                    .iter()
                    .map(spg_engine::eval::value_to_text)
                    .collect();
                cells.join(":")
            })
            .collect::<Vec<_>>()
            .join(" "),
        other => panic!("{sql}: {other:?}"),
    }
}

fn engine() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE pa (id int PRIMARY KEY, x int)",
        "CREATE TABLE ch (id int PRIMARY KEY, pid int REFERENCES pa \
         ON DELETE CASCADE ON UPDATE CASCADE)",
        "CREATE TABLE t (a int PRIMARY KEY, b int)",
        "CREATE TABLE u (a int)",
        "CREATE VIEW v AS SELECT a FROM u",
        "INSERT INTO pa VALUES (1, 0), (2, 0), (3, 0)",
        "INSERT INTO ch VALUES (10, 1), (20, 2), (30, 3)",
        "INSERT INTO t VALUES (1, 0)",
    ] {
        run(&mut e, sql, AUTO);
    }
    e
}

const LEVELS: [&str; 3] = ["READ COMMITTED", "REPEATABLE READ", "SERIALIZABLE"];

#[test]
fn a_cascade_survives_rows_committed_to_the_child() {
    for level in LEVELS {
        for (write, children) in [
            ("DELETE FROM pa WHERE id = 3", "10:1 20:1 40:2"),
            ("UPDATE pa SET id = 33 WHERE id = 3", "10:1 20:1 30:33 40:2"),
        ] {
            let mut e = engine();
            run(&mut e, &format!("BEGIN ISOLATION LEVEL {level}"), A);
            run(&mut e, write, A);
            run(&mut e, "INSERT INTO ch VALUES (40, 2)", AUTO);
            run(&mut e, "UPDATE ch SET pid = 1 WHERE id = 20", AUTO);
            run(&mut e, "COMMIT", A);
            let left = rows(&mut e, "SELECT id, pid FROM ch ORDER BY id");
            assert_eq!(left, children, "{level}: {write}");
        }
    }
}

#[test]
fn a_frozen_snapshot_does_not_lose_anothers_update() {
    for level in ["REPEATABLE READ", "SERIALIZABLE"] {
        let mut e = engine();
        run(&mut e, &format!("BEGIN ISOLATION LEVEL {level}"), A);
        assert!(e.execute_in("SELECT b FROM t", A).is_ok());
        run(&mut e, "INSERT INTO v VALUES (7)", A);
        run(&mut e, "UPDATE t SET b = 5", AUTO);
        // on PostgreSQL the UPDATE fails, here the COMMIT may
        let ended = e
            .execute_in("UPDATE t SET b = b + 1", A)
            .and_then(|_| e.execute_in("COMMIT", A));
        assert!(
            matches!(ended, Err(EngineError::SerializationFailure(_))),
            "{level}: {ended:?}"
        );
        assert_eq!(rows(&mut e, "SELECT a, b FROM t"), "1:5", "{level}");
        assert_eq!(rows(&mut e, "SELECT count(*) FROM u"), "0", "{level}");
    }
}

/// A parent's DELETE that finds a child row another transaction holds waits
/// having written nothing: run again, it still deletes the parent.
#[test]
fn a_cascade_that_waits_runs_again_whole() {
    let mut e = engine();
    run(&mut e, "BEGIN", B);
    run(&mut e, "UPDATE ch SET id = 31 WHERE id = 30", B);
    run(&mut e, "BEGIN", A);
    let waits = e.execute_in("DELETE FROM pa WHERE id = 3", A);
    assert!(
        matches!(waits, Err(EngineError::LockWouldBlock)),
        "{waits:?}"
    );
    run(&mut e, "COMMIT", B);
    match e.execute_in("DELETE FROM pa WHERE id = 3", A) {
        Ok(QueryResult::CommandOk { affected: 1, .. }) => {}
        other => panic!("{other:?}"),
    }
    run(&mut e, "COMMIT", A);
    assert_eq!(rows(&mut e, "SELECT id FROM pa ORDER BY id"), "1 2");
    assert_eq!(
        rows(&mut e, "SELECT id, pid FROM ch ORDER BY id"),
        "10:1 20:2"
    );
}

/// Two keys that act on one child row act on the same one in turn.
#[test]
fn two_keys_act_on_one_child_row() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE p (id int PRIMARY KEY, k int UNIQUE)",
        "CREATE TABLE c (id int, a int REFERENCES p (id) ON UPDATE CASCADE ON DELETE SET NULL, \
         b int DEFAULT 9 REFERENCES p (k) ON UPDATE CASCADE ON DELETE SET DEFAULT)",
        "INSERT INTO p VALUES (1, 10), (2, 9)",
        "INSERT INTO c VALUES (1, 1, 10)",
        "UPDATE p SET id = 5, k = 50 WHERE id = 1",
    ] {
        run(&mut e, sql, AUTO);
    }
    assert_eq!(rows(&mut e, "SELECT * FROM c"), "1:5:50");
    run(&mut e, "DELETE FROM p WHERE id = 5", AUTO);
    assert_eq!(rows(&mut e, "SELECT id, a IS NULL, b FROM c"), "1:true:9");
}

/// Keys in a cycle: an UPDATE's own row is rewritten by its cascade, and
/// stays one row with both changes.
#[test]
fn an_update_its_own_cascade_comes_back_to() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE m (id int PRIMARY KEY, r int, v int)",
        "CREATE TABLE n (id int PRIMARY KEY REFERENCES m (id) ON UPDATE CASCADE)",
        "INSERT INTO m VALUES (1, 1, 0), (2, 2, 0)",
        "INSERT INTO n VALUES (1), (2)",
        "ALTER TABLE m ADD FOREIGN KEY (r) REFERENCES n (id) ON UPDATE CASCADE",
        "UPDATE m SET id = 7, v = 5 WHERE id = 1",
    ] {
        run(&mut e, sql, AUTO);
    }
    assert_eq!(rows(&mut e, "SELECT * FROM m ORDER BY id"), "2:2:0 7:7:5");
    assert_eq!(rows(&mut e, "SELECT * FROM n ORDER BY id"), "2 7");
}

/// A child another transaction wrote since the snapshot: the action cannot
/// change it, nor leave it without a parent.
#[test]
fn a_cascade_under_a_frozen_snapshot_fails_on_a_newer_child() {
    for level in ["REPEATABLE READ", "SERIALIZABLE"] {
        for write in [
            "DELETE FROM pa WHERE id = 3",
            "UPDATE pa SET id = 33 WHERE id = 3",
        ] {
            for other in [
                "INSERT INTO ch VALUES (50, 3)",
                "UPDATE ch SET id = 31 WHERE id = 30",
            ] {
                let mut e = engine();
                run(&mut e, &format!("BEGIN ISOLATION LEVEL {level}"), A);
                assert!(e.execute_in("SELECT * FROM pa", A).is_ok());
                run(&mut e, other, AUTO);
                let ended = e
                    .execute_in(write, A)
                    .and_then(|_| e.execute_in("COMMIT", A));
                assert!(
                    matches!(ended, Err(EngineError::SerializationFailure(_))),
                    "{level}: {other}; {write}: {ended:?}"
                );
                let _ = e.execute_in("ROLLBACK", A);
                let kept = rows(&mut e, "SELECT count(*) FROM pa WHERE id = 3");
                assert_eq!(kept, "1", "{level}: {other}; {write}");
            }
        }
    }
}

/// A child written through a view whose parent another transaction deleted
/// since the snapshot.
#[test]
fn a_child_written_through_a_view_keeps_its_parent() {
    let mut e = engine();
    run(&mut e, "CREATE VIEW chv AS SELECT id, pid FROM ch", AUTO);
    run(&mut e, "BEGIN ISOLATION LEVEL REPEATABLE READ", A);
    assert!(e.execute_in("SELECT * FROM pa", A).is_ok());
    run(&mut e, "DELETE FROM pa WHERE id = 2", AUTO);
    let ended = e
        .execute_in("INSERT INTO chv VALUES (60, 2)", A)
        .and_then(|_| e.execute_in("COMMIT", A));
    assert!(ended.is_err(), "{ended:?}");
    let _ = e.execute_in("ROLLBACK", A);
    assert_eq!(
        rows(&mut e, "SELECT id, pid FROM ch ORDER BY id"),
        "10:1 30:3"
    );
}

/// What others committed before a statement that had to wait stays.
#[test]
fn a_cascade_that_waits_keeps_others_rows() {
    let mut e = engine();
    run(&mut e, "CREATE TABLE log (w int)", AUTO);
    run(&mut e, "BEGIN", A);
    run(&mut e, "DELETE FROM pa WHERE id = 1", A);
    run(&mut e, "INSERT INTO log VALUES (1)", A);
    run(&mut e, "INSERT INTO log VALUES (2)", AUTO);
    run(&mut e, "BEGIN", B);
    run(&mut e, "UPDATE ch SET id = 31 WHERE id = 30", B);
    let waits = e.execute_in("DELETE FROM pa WHERE id = 3", A);
    assert!(
        matches!(waits, Err(EngineError::LockWouldBlock)),
        "{waits:?}"
    );
    run(&mut e, "COMMIT", B);
    run(&mut e, "DELETE FROM pa WHERE id = 3", A);
    run(&mut e, "COMMIT", A);
    assert_eq!(rows(&mut e, "SELECT w FROM log ORDER BY w"), "1 2");
    assert_eq!(rows(&mut e, "SELECT id FROM ch"), "20");
}

/// A transaction alone: no version of its own is a conflict.
#[test]
fn a_frozen_snapshot_does_not_conflict_with_itself() {
    let cases: [(&[&str], &str, &str); 6] = [
        (
            &[
                "INSERT INTO pa VALUES (5, 0)",
                "INSERT INTO ch VALUES (50, 5)",
                "DELETE FROM pa WHERE id = 5",
            ],
            "1 2 3",
            "10:1 20:2 30:3",
        ),
        (
            &[
                "INSERT INTO ch VALUES (50, 3)",
                "UPDATE pa SET id = 33 WHERE id = 3",
            ],
            "1 2 33",
            "10:1 20:2 30:33 50:33",
        ),
        (
            &[
                "SAVEPOINT s",
                "UPDATE pa SET x = 1 WHERE id = 1",
                "DELETE FROM pa WHERE id = 3",
            ],
            "1 2",
            "10:1 20:2",
        ),
        (
            &["WITH x AS (INSERT INTO ch VALUES (60, 3) RETURNING id) \
                 DELETE FROM pa WHERE id = 3 AND EXISTS (SELECT 1 FROM x)"],
            "1 2",
            "10:1 20:2",
        ),
        (
            &["UPDATE pa SET x = 1", "UPDATE ch SET id = id + 1"],
            "1 2 3",
            "11:1 21:2 31:3",
        ),
        (
            &[
                "SET session_replication_role = replica",
                "DELETE FROM pa WHERE id = 1",
                "SET session_replication_role = origin",
                "UPDATE ch SET id = 21 WHERE id = 20",
            ],
            "2 3",
            "10:1 21:2 30:3",
        ),
    ];
    for (writes, parents, children) in cases {
        for (other, seen) in [(None, ""), (Some("INSERT INTO t VALUES (9, 9)"), " 9")] {
            let mut e = engine();
            run(&mut e, "BEGIN ISOLATION LEVEL REPEATABLE READ", A);
            for w in writes {
                run(&mut e, w, A);
            }
            if let Some(sql) = other {
                run(&mut e, sql, AUTO);
            }
            run(&mut e, "COMMIT", A);
            let pa = rows(&mut e, "SELECT id FROM pa ORDER BY id");
            assert_eq!(pa, parents, "{writes:?} {other:?}");
            let ch = rows(&mut e, "SELECT id, pid FROM ch ORDER BY id");
            assert_eq!(ch, children, "{writes:?} {other:?}");
            let t = rows(&mut e, "SELECT a FROM t ORDER BY a");
            assert_eq!(t, format!("1{seen}"), "{writes:?} {other:?}");
        }
    }
}

/// A child of a parent that had none in the snapshot.
#[test]
fn a_parent_without_children_in_the_snapshot() {
    for before in ["SELECT 1", "CREATE TABLE z ()"] {
        let mut e = engine();
        run(&mut e, "INSERT INTO pa VALUES (4, 0)", AUTO);
        run(&mut e, "BEGIN ISOLATION LEVEL REPEATABLE READ", A);
        assert!(e.execute_in(before, A).is_ok());
        assert!(e.execute_in("SELECT * FROM pa", A).is_ok());
        run(&mut e, "INSERT INTO ch VALUES (50, 4)", AUTO);
        let ended = e
            .execute_in("DELETE FROM pa WHERE id = 4", A)
            .and_then(|_| e.execute_in("COMMIT", A));
        assert!(
            matches!(ended, Err(EngineError::SerializationFailure(_))),
            "{before}: {ended:?}"
        );
        let _ = e.execute_in("ROLLBACK", A);
        assert_eq!(rows(&mut e, "SELECT count(*) FROM pa WHERE id = 4"), "1");
    }
}

/// The rows ON CONFLICT DO UPDATE and MERGE write, when the actions of their
/// own keys come back to them.
#[test]
fn an_upsert_and_a_merge_their_own_cascade_comes_back_to() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE m (id int PRIMARY KEY, r int, v int)",
        "CREATE TABLE n (id int PRIMARY KEY REFERENCES m (id) ON UPDATE CASCADE)",
        "INSERT INTO m VALUES (1, 1, 0), (2, 2, 0)",
        "INSERT INTO n VALUES (1), (2)",
        "ALTER TABLE m ADD FOREIGN KEY (r) REFERENCES n (id) ON UPDATE CASCADE",
        "INSERT INTO m VALUES (1, 1, 0) ON CONFLICT (id) DO UPDATE SET id = 7, v = 5",
        "CREATE TABLE s (id int PRIMARY KEY, p int REFERENCES s ON UPDATE CASCADE)",
        "INSERT INTO s VALUES (1, NULL), (2, 1)",
        "MERGE INTO s USING (VALUES (1), (2)) q (i) ON s.id = q.i \
         WHEN MATCHED AND s.id = 1 THEN UPDATE SET id = 10 WHEN MATCHED THEN DELETE",
    ] {
        run(&mut e, sql, AUTO);
    }
    assert_eq!(rows(&mut e, "SELECT * FROM m ORDER BY id"), "2:2:0 7:7:5");
    assert_eq!(rows(&mut e, "SELECT * FROM n ORDER BY id"), "2 7");
    assert_eq!(rows(&mut e, "SELECT id FROM s"), "10");
}

/// An UPDATE of a partitioned table that waits in one partition has not
/// written the one before it.
#[test]
fn an_update_that_waits_in_a_partition_writes_once() {
    for sql in [
        "UPDATE pt SET v = v + 1",
        "WITH w AS (UPDATE o SET v = v + 1 RETURNING 1) UPDATE pt SET v = v + 1 WHERE k = 11",
    ] {
        let mut root = Engine::new();
        root.detach_world();
        let mut e = root.enter_write();
        for sql in [
            "CREATE TABLE pt (k int, v int) PARTITION BY RANGE (k)",
            "CREATE TABLE p1 PARTITION OF pt FOR VALUES FROM (0) TO (10)",
            "CREATE TABLE p2 PARTITION OF pt FOR VALUES FROM (10) TO (20)",
            "INSERT INTO pt VALUES (1, 0), (11, 0)",
            "CREATE TABLE o (v int)",
            "INSERT INTO o VALUES (0)",
        ] {
            run(&mut e, sql, AUTO);
        }
        run(&mut e, "BEGIN", B);
        run(&mut e, "UPDATE pt SET v = v WHERE k = 11", B);
        run(&mut e, "BEGIN", A);
        // in place, as the server runs one
        e.begin_row_redo(A);
        let waits = e.execute_in(sql, A);
        assert!(
            matches!(waits, Err(EngineError::LockWouldBlock)),
            "{sql}: {waits:?}"
        );
        run(&mut e, "COMMIT", B);
        run(&mut e, sql, A);
        run(&mut e, "COMMIT", A);
        let total = "SELECT sum(v) FROM (SELECT v FROM pt UNION ALL SELECT v FROM o) q";
        assert_eq!(rows(&mut e, total), "2", "{sql}");
    }
}

/// The key's columns need not have one type, and a key that does not fire
/// says nothing about the others on its parent.
#[test]
fn a_hidden_child_is_found_by_every_key_that_fires() {
    for (setup, before) in [
        ("SELECT 1", "SELECT 1"),
        (
            "CREATE TABLE c2 (p bigint REFERENCES big); ALTER TABLE c2 DISABLE TRIGGER ALL",
            "UPDATE big SET x = 1 WHERE id = 4",
        ),
    ] {
        let mut e = Engine::new();
        for sql in [
            "CREATE TABLE big (id bigint PRIMARY KEY, x int)",
            "CREATE TABLE c1 (p int REFERENCES big)",
            "INSERT INTO big VALUES (4, 0), (5, 0)",
        ]
        .into_iter()
        .chain(setup.split("; "))
        {
            run(&mut e, sql, AUTO);
        }
        run(&mut e, "BEGIN ISOLATION LEVEL REPEATABLE READ", A);
        run(&mut e, "SELECT * FROM big", A);
        run(&mut e, "INSERT INTO c1 VALUES (4)", AUTO);
        let ended = e
            .execute_in(before, A)
            .and_then(|_| e.execute_in("DELETE FROM big WHERE id = 4", A))
            .and_then(|_| e.execute_in("COMMIT", A));
        assert!(ended.is_err(), "{before}: {ended:?}");
        let _ = e.execute_in("ROLLBACK", A);
        assert_eq!(rows(&mut e, "SELECT count(*) FROM big"), "2", "{before}");
    }
}

/// Going back to a savepoint keeps what others committed since.
#[test]
fn a_savepoint_gone_back_to_keeps_others_rows() {
    let mut e = engine();
    run(&mut e, "CREATE TABLE log (w int)", AUTO);
    run(&mut e, "BEGIN", A);
    run(&mut e, "DELETE FROM pa WHERE id = 1", A);
    run(&mut e, "INSERT INTO log VALUES (1)", A);
    run(&mut e, "SAVEPOINT s", A);
    run(&mut e, "INSERT INTO log VALUES (2)", AUTO);
    run(&mut e, "INSERT INTO log VALUES (3)", A);
    run(&mut e, "ROLLBACK TO s", A);
    run(&mut e, "COMMIT", A);
    assert_eq!(rows(&mut e, "SELECT w FROM log ORDER BY w"), "1 2");
}

/// A table that refers to itself: the rows the UPDATE writes are its
/// children too, read as it leaves them.
#[test]
fn a_row_that_refers_to_itself_follows_its_key() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE tr (id int PRIMARY KEY, up int REFERENCES tr ON UPDATE CASCADE)",
        "INSERT INTO tr VALUES (1, 1), (2, 1), (3, 2)",
        "CREATE TABLE na (id int PRIMARY KEY, up int REFERENCES na)",
        "INSERT INTO na VALUES (5, NULL), (4, NULL), (1, 5)",
        "CREATE TABLE sn (id int PRIMARY KEY, up int REFERENCES sn ON UPDATE SET NULL)",
        "INSERT INTO sn VALUES (1, NULL), (2, NULL)",
        "UPDATE sn SET id = CASE id WHEN 1 THEN 10 ELSE id END, up = CASE id WHEN 2 THEN 1 END",
    ] {
        run(&mut e, sql, AUTO);
    }
    let left = rows(&mut e, "SELECT id, coalesce(up, 0) FROM sn ORDER BY id");
    assert_eq!(left, "2:0 10:0");
    for (sql, want) in [
        ("UPDATE tr SET id = 10 WHERE id = 1", "2:10 3:2 10:10"),
        ("UPDATE tr SET id = id + 100", "102:110 103:102 110:110"),
        (
            "UPDATE tr SET id = 5, up = 5 WHERE id = 110",
            "5:5 102:5 103:102",
        ),
    ] {
        run(&mut e, sql, AUTO);
        assert_eq!(rows(&mut e, "SELECT * FROM tr ORDER BY id"), want, "{sql}");
    }
    for (sql, want) in [
        (
            "UPDATE na SET id = id + 1 WHERE id > 3",
            Some("1:5 5:0 6:0"),
        ),
        ("UPDATE na SET id = 9 WHERE id = 5", None),
        (
            "UPDATE na SET id = 9, up = 9 WHERE id = 1",
            Some("5:0 6:0 9:9"),
        ),
        ("UPDATE na SET id = 8 WHERE id = 9", None),
    ] {
        match want {
            Some(want) => {
                run(&mut e, sql, AUTO);
                let all = "SELECT id, coalesce(up, 0) FROM na ORDER BY id";
                assert_eq!(rows(&mut e, all), want, "{sql}");
            }
            None => assert!(e.execute(sql).is_err(), "{sql}"),
        }
    }
}
