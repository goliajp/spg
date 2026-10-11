//! 9.2.0 — MERGE's source takes `AS alias`, `AS alias(cols)` and, since
//! PostgreSQL 16, a subquery with no alias. All three were refused as
//! `MERGE USING (subquery) requires an alias` or a syntax error at AS.
//! With them, a MERGE inside a transaction is checked at COMMIT against
//! its deferred keys and rolled back to a savepoint, as PostgreSQL 18.6
//! does.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

fn code(s: &mut std::net::TcpStream, sql: &str) -> Option<String> {
    let msgs = query(s, sql);
    msgs.iter()
        .find(|m| m.ty == b'E')
        .and_then(|e| field(&e.body, b'C'))
}

#[test]
fn a_merge_source_takes_every_spelling() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE u (id int)");
    for sql in [
        "MERGE INTO u USING (SELECT 2 AS x) v ON u.id = v.x WHEN NOT MATCHED THEN INSERT VALUES (v.x)",
        "MERGE INTO u USING (SELECT 3 AS x) AS v ON u.id = v.x WHEN NOT MATCHED THEN INSERT VALUES (v.x)",
        "MERGE INTO u USING (VALUES (4)) v(x) ON u.id = v.x WHEN NOT MATCHED THEN INSERT VALUES (v.x)",
        "MERGE INTO u USING (VALUES (5)) AS v(x) ON u.id = v.x WHEN NOT MATCHED THEN INSERT VALUES (v.x)",
        "MERGE INTO u USING (SELECT 6 AS x) ON u.id = x WHEN NOT MATCHED THEN INSERT VALUES (x)",
        "MERGE INTO u USING u AS w ON u.id = w.id WHEN MATCHED THEN UPDATE SET id = w.id",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT id FROM u ORDER BY id"), "2,3,4,5,6");

    for sql in [
        "CREATE TABLE p (id int PRIMARY KEY)",
        "CREATE TABLE c (id int PRIMARY KEY, pid int REFERENCES p DEFERRABLE INITIALLY DEFERRED)",
        "CREATE TABLE k (id int, CONSTRAINT uk UNIQUE (id) DEFERRABLE INITIALLY DEFERRED)",
        "INSERT INTO k VALUES (1)",
        "BEGIN",
        "MERGE INTO k USING (VALUES (2)) AS v(x) ON k.id = v.x WHEN NOT MATCHED THEN INSERT VALUES (1)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(code(&mut s, "COMMIT").as_deref(), Some("23505"));
    assert_eq!(one(&mut s, "SELECT count(*) FROM k"), "1");
    for sql in [
        "INSERT INTO p VALUES (1)",
        "BEGIN",
        "MERGE INTO c USING (VALUES (5, 1)) AS v(a, b) ON c.id = v.a \
         WHEN NOT MATCHED THEN INSERT VALUES (v.a, v.b)",
        "SAVEPOINT sp",
        "MERGE INTO c USING (VALUES (5, 1)) AS v(a, b) ON c.id = v.a WHEN MATCHED THEN DELETE",
        "ROLLBACK TO SAVEPOINT sp",
        "COMMIT",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT * FROM c"), "5|1");
    ok(&mut s, "BEGIN");
    ok(
        &mut s,
        "MERGE INTO c USING (VALUES (5)) AS v(a) ON c.id = v.a WHEN MATCHED THEN UPDATE SET pid = 77",
    );
    assert_eq!(code(&mut s, "COMMIT").as_deref(), Some("23503"));
    assert_eq!(one(&mut s, "SELECT * FROM c"), "5|1");
    child.kill().unwrap();
    child.wait().unwrap();
}
