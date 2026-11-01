//! 9.2.0 — the UPDATE arm of `INSERT … ON CONFLICT DO UPDATE` is held to
//! everything a plain UPDATE is, as on PostgreSQL 18.6. It checked only
//! the unique and exclusion rules, so it wrote a key its parent did not
//! have, a value its CHECK refused, a row its row-security policy
//! refused, left a generated column stale, and moved a key that children
//! still referenced without restricting or cascading.

use crate::common;
use crate::e2e_drop_column_920::{err, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const UPSERT: &str = "INSERT INTO a(id, w) VALUES (1, 1) ON CONFLICT (id) DO UPDATE SET";

#[test]
fn a_do_update_is_checked_as_an_update() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    for sql in [
        "CREATE TABLE p(k int PRIMARY KEY)",
        "INSERT INTO p VALUES (1), (2), (-1)",
        "CREATE TABLE a(id int PRIMARY KEY, w int NOT NULL CHECK (w > 0) REFERENCES p(k), \
         g int GENERATED ALWAYS AS (w * 10) STORED)",
        "INSERT INTO a(id, w) VALUES (1, 1)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err(&mut s, &format!("{UPSERT} w = 9")),
        "23503 insert or update on table \"a\" violates foreign key constraint \"a_w_fkey\""
    );
    assert_eq!(
        err(&mut s, &format!("{UPSERT} w = -1")),
        "23514 new row for relation \"a\" violates check constraint \"a_w_check\""
    );
    assert_eq!(
        err(&mut s, &format!("{UPSERT} w = NULL")),
        "23502 null value in column \"w\" of relation \"a\" violates not-null constraint"
    );
    ok(&mut s, &format!("{UPSERT} w = 2"));
    assert_eq!(ok(&mut s, "SELECT * FROM a"), ["1|2|20"]);
}

#[test]
fn a_do_update_of_a_referenced_key_restricts_or_cascades() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    for sql in [
        "CREATE TABLE a(id int PRIMARY KEY, w int)",
        "CREATE TABLE c(x int REFERENCES a(id))",
        "INSERT INTO a VALUES (1, 1)",
        "INSERT INTO c VALUES (1)",
        "CREATE TABLE a2(id int PRIMARY KEY, w int)",
        "CREATE TABLE c2(x int REFERENCES a2(id) ON UPDATE CASCADE)",
        "INSERT INTO a2 VALUES (1, 1)",
        "INSERT INTO c2 VALUES (1)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err(
            &mut s,
            "INSERT INTO a VALUES (1, 1) ON CONFLICT (id) DO UPDATE SET id = 5"
        ),
        "23503 update or delete on table \"a\" violates foreign key constraint \"c_x_fkey\" \
         on table \"c\""
    );
    ok(
        &mut s,
        "INSERT INTO a2 VALUES (1, 1) ON CONFLICT (id) DO UPDATE SET id = 5",
    );
    assert_eq!(ok(&mut s, "SELECT * FROM c2"), ["5"]);
}

#[test]
fn a_do_update_meets_the_update_policys_with_check() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    for sql in [
        "CREATE TABLE r(id int PRIMARY KEY, w int)",
        "ALTER TABLE r ENABLE ROW LEVEL SECURITY",
        "CREATE POLICY rs ON r FOR SELECT USING (true)",
        "CREATE POLICY ri ON r FOR INSERT WITH CHECK (true)",
        "CREATE POLICY ru ON r FOR UPDATE USING (true) WITH CHECK (w < 5)",
        "CREATE ROLE u LOGIN",
        "GRANT SELECT, INSERT, UPDATE ON r TO u",
        "INSERT INTO r VALUES (1, 1)",
        "SET ROLE u",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err(
            &mut s,
            "INSERT INTO r VALUES (1, 1) ON CONFLICT (id) DO UPDATE SET w = 9"
        ),
        "42501 new row violates row-level security policy for table \"r\""
    );
    ok(&mut s, "RESET ROLE");
    assert_eq!(ok(&mut s, "SELECT * FROM r"), ["1|1"]);
}
