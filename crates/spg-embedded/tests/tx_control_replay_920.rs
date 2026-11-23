//! 9.2.0 — what a crash leaves of a transaction is what its statements
//! left of it: the log followed transaction control by the first words of
//! its text. `ABORT`, a comment before it, a quoted savepoint name, a
//! savepoint name used twice and a COMMIT of a failed block were missed,
//! so rows rolled back came back, or committed ones went. Each script is
//! run, read, and read again after a crash.

use spg_embedded::{Database, QueryResult, Value};

fn ints(db: &mut Database) -> Vec<i32> {
    let QueryResult::Rows { rows, .. } = db.execute("SELECT a FROM t ORDER BY a").unwrap() else {
        panic!("rows");
    };
    let int = |v: &Value| match v {
        Value::Int(n) => *n,
        v => panic!("{v:?}"),
    };
    rows.iter().map(|r| int(&r.values[0])).collect()
}

#[test]
fn a_crash_leaves_what_the_transaction_left() {
    let cases: &[(&[&str], &[i32])] = &[
        (&["BEGIN", "I1", "ABORT", "I2"], &[2]),
        (&["/* c */ BEGIN", "I1", "ROLLBACK", "I2"], &[2]),
        (&["BEGIN", "I1", "-- c\nROLLBACK", "I2"], &[2]),
        (&["BEGIN", "I1", "/* c */ COMMIT", "I2"], &[1, 2]),
        (
            &[
                "BEGIN",
                "I1",
                "COMMIT AND CHAIN",
                "I2",
                "ROLLBACK AND CHAIN",
                "I3",
                "END",
            ],
            &[1, 3],
        ),
        (&["BEGIN", "I1", "BEGIN", "I2", "COMMIT"], &[1, 2]),
        (&["BEGIN", "I1", "selct", "COMMIT", "I2"], &[2]),
        (&["/* c */ INSERT INTO t VALUES (1) RETURNING a"], &[1]),
        (&["START TRANSACTION", "I1", "END", "I2"], &[1, 2]),
        (&["BEGIN", "I1", "SELECT nosuch()", "COMMIT", "I2"], &[2]),
        (
            &[
                "BEGIN",
                "I1",
                "SAVEPOINT \"a b\"",
                "I2",
                "ROLLBACK TO \"a b\"",
                "COMMIT",
            ],
            &[1],
        ),
        (
            &[
                "BEGIN",
                "I1",
                "SAVEPOINT s",
                "I2",
                "ROLLBACK WORK TO s",
                "I3",
                "COMMIT",
            ],
            &[1, 3],
        ),
        (
            &[
                "BEGIN",
                "I1",
                "SAVEPOINT s;",
                "I2",
                "rollback to SAVEPOINT S;",
                "COMMIT;",
            ],
            &[1],
        ),
        (
            &[
                "BEGIN",
                "SAVEPOINT s",
                "I1",
                "SAVEPOINT s",
                "I2",
                "RELEASE s",
                "ROLLBACK TO s",
                "I3",
                "COMMIT",
            ],
            &[3],
        ),
        (
            &[
                "BEGIN",
                "SAVEPOINT s",
                "I1",
                "SAVEPOINT s",
                "I2",
                "ROLLBACK TO s",
                "I3",
                "COMMIT",
            ],
            &[1, 3],
        ),
        (
            &[
                "BEGIN",
                "I1",
                "SAVEPOINT s",
                "I2",
                "SELECT nosuch()",
                "ROLLBACK TO s",
                "I3",
                "COMMIT",
            ],
            &[1, 3],
        ),
    ];
    let mut wrong = Vec::new();
    for (script, want) in cases {
        for first_on_copy in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("db");
            let mut db = Database::open_path(&path).unwrap();
            db.execute("CREATE TABLE t (a int)").unwrap();
            let mut ran = Vec::new();
            for (i, s) in script.iter().enumerate() {
                let sql = match *s {
                    "I1" => "INSERT INTO t VALUES (1)",
                    "I2" => "INSERT INTO t VALUES (2)",
                    "I3" => "INSERT INTO t VALUES (3)",
                    s => s,
                };
                if let Err(e) = db.execute(sql) {
                    ran.push(format!("{sql}: {e}"));
                }
                if i == 0 && first_on_copy {
                    db.execute("CREATE TABLE other (x int)").unwrap();
                }
            }
            let live = ints(&mut db);
            std::mem::forget(db);
            Database::force_unlock(&path).unwrap();
            let again = ints(&mut Database::open_path(&path).unwrap());
            if live != *want || again != *want {
                wrong.push(format!("{script:?} copy {first_on_copy}: live {live:?}, replayed {again:?}, want {want:?}; {ran:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A COMMIT that fails ends the transaction; what follows is its own.
#[test]
fn a_commit_that_fails_keeps_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let mut db = Database::open_path(&path).unwrap();
    for sql in [
        "CREATE TABLE p (a int PRIMARY KEY)",
        "CREATE TABLE c (a int REFERENCES p DEFERRABLE INITIALLY DEFERRED)",
        "CREATE TABLE t (a int)",
        "BEGIN",
        "INSERT INTO t VALUES (1)",
        "INSERT INTO c VALUES (9)",
    ] {
        db.execute(sql).unwrap();
    }
    db.execute("COMMIT").unwrap_err();
    db.execute("INSERT INTO t VALUES (2)").unwrap();
    assert_eq!(ints(&mut db), [2]);
    std::mem::forget(db);
    Database::force_unlock(&path).unwrap();
    assert_eq!(ints(&mut Database::open_path(&path).unwrap()), [2]);
}

/// A row named by a cursor is the one replayed, though the cursor's own
/// rows may come in another order then.
#[test]
fn a_row_named_by_a_cursor_is_replayed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let mut db = Database::open_path(&path).unwrap();
    for sql in [
        "CREATE TABLE t (a int PRIMARY KEY, b int)",
        "INSERT INTO t VALUES (1, 1), (2, 2), (3, 3)",
        "BEGIN",
        "DECLARE c CURSOR FOR SELECT * FROM t ORDER BY a DESC",
        "FETCH c",
        "/* c */ DELETE FROM t WHERE CURRENT OF c",
        "FETCH c",
        "PREPARE p AS UPDATE t SET a = 20 WHERE CURRENT OF c",
        "EXECUTE p",
        "COMMIT",
        "BEGIN",
        "DECLARE c CURSOR FOR SELECT count(*) FROM t",
        "FETCH c",
    ] {
        db.execute(sql).unwrap();
    }
    db.execute("DELETE FROM t WHERE CURRENT OF c").unwrap_err();
    db.execute("SELECT 1").unwrap_err();
    db.execute("ROLLBACK").unwrap();
    assert_eq!(ints(&mut db), [1, 20]);
    std::mem::forget(db);
    Database::force_unlock(&path).unwrap();
    assert_eq!(ints(&mut Database::open_path(&path).unwrap()), [1, 20]);
}
