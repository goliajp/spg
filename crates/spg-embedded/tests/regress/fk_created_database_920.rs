//! 9.2.0 — foreign keys in a database made by CREATE DATABASE act as they
//! do in the datadir's own: an UPDATE or DELETE of a parent cascades,
//! nulls or defaults its children, and a RESTRICT refuses. A statement
//! named the parent as written (`p`) while the key recorded its catalog
//! key (`x1\0public\0p`), so in such a database no action ran and every
//! child was left an orphan. And, there and everywhere, a self-reference
//! may name any row of its own statement, as PostgreSQL 18.6 checks the
//! key when the statement ends. Results are PostgreSQL 18.6's.

use spg_embedded::Database;
use spg_storage::Value;

fn rows(db: &mut Database, sql: &str) -> Vec<String> {
    db.query(sql)
        .unwrap()
        .into_iter()
        .map(|r| {
            r.iter()
                .map(|v| match v {
                    Value::Null => String::new(),
                    Value::Text(s) => s.to_string(),
                    other => spg_engine::eval::value_to_text(other),
                })
                .collect::<Vec<_>>()
                .join("|")
        })
        .collect()
}

#[test]
fn foreign_key_actions_run_in_a_created_database() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE DATABASE x1").unwrap();
    db.execute("SET spg.database = 'x1'").unwrap();
    for sql in [
        "CREATE TABLE p (id int PRIMARY KEY, v int)",
        "CREATE TABLE c (id int PRIMARY KEY, pid int REFERENCES p ON UPDATE CASCADE ON DELETE CASCADE)",
        "CREATE TABLE n (id int PRIMARY KEY, pid int REFERENCES p ON UPDATE SET NULL ON DELETE SET NULL)",
        "CREATE TABLE d (id int PRIMARY KEY, pid int DEFAULT 2 REFERENCES p ON UPDATE SET DEFAULT ON DELETE SET DEFAULT)",
        "CREATE TABLE r (id int PRIMARY KEY, pid int REFERENCES p ON UPDATE RESTRICT ON DELETE RESTRICT)",
        "CREATE TABLE g (id int PRIMARY KEY, cid int REFERENCES c ON UPDATE CASCADE ON DELETE CASCADE)",
        "INSERT INTO p VALUES (1, 0), (2, 0), (3, 0)",
        "INSERT INTO c VALUES (10, 1), (11, 3)",
        "INSERT INTO g VALUES (100, 10)",
        "INSERT INTO n VALUES (20, 1)",
        "INSERT INTO d VALUES (30, 1)",
        "INSERT INTO r VALUES (40, 3)",
        "UPDATE p SET id = 5 WHERE id = 1",
    ] {
        db.execute(sql).unwrap();
    }
    for sql in [
        "UPDATE p SET id = 6 WHERE id = 3",
        "DELETE FROM p WHERE id = 3",
    ] {
        let err = db.execute(sql).unwrap_err().to_string();
        assert!(
            err.contains("violates RESTRICT setting of foreign key constraint \"r_pid_fkey\""),
            "{sql}: {err}"
        );
    }
    assert_eq!(
        rows(&mut db, "SELECT id, pid FROM c ORDER BY id"),
        ["10|5", "11|3"]
    );
    assert_eq!(
        rows(&mut db, "SELECT id, cid FROM g ORDER BY id"),
        ["100|10"]
    );
    assert_eq!(rows(&mut db, "SELECT id, pid FROM n"), ["20|"]);
    assert_eq!(rows(&mut db, "SELECT id, pid FROM d"), ["30|2"]);
    db.execute("DELETE FROM p WHERE id = 5").unwrap();
    assert_eq!(rows(&mut db, "SELECT count(*) FROM c"), ["1"]);
    assert_eq!(rows(&mut db, "SELECT count(*) FROM g"), ["0"]);
    let err = db
        .execute("INSERT INTO c VALUES (12, 99)")
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("violates foreign key constraint \"c_pid_fkey\""),
        "{err}"
    );
    // a self-reference, there and in the datadir's own database
    for database in ["x1", "postgres"] {
        db.execute(&format!("SET spg.database = '{database}'"))
            .unwrap();
        db.execute("CREATE TABLE s (id int PRIMARY KEY, up int REFERENCES s)")
            .unwrap();
        db.execute("INSERT INTO s VALUES (1, NULL), (2, 1), (3, 2)")
            .unwrap();
        db.execute("INSERT INTO s VALUES (6, 6), (5, 4), (4, 1)")
            .unwrap();
        let err = db
            .execute("DELETE FROM s WHERE id = 1")
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("violates foreign key constraint \"s_up_fkey\""),
            "{database}: {err}"
        );
        assert_eq!(rows(&mut db, "SELECT count(*) FROM s"), ["6"], "{database}");
        db.execute(
            "CREATE TABLE s2 (a int, b int, pa int, pb int, PRIMARY KEY (a, b), \
             FOREIGN KEY (pa, pb) REFERENCES s2)",
        )
        .unwrap();
        db.execute("INSERT INTO s2 VALUES (1, 1, 2, 2), (2, 2, NULL, NULL)")
            .unwrap();
    }
}
