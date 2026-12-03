//! 9.2.0 — an UPDATE that moves a referenced key fires the statement
//! triggers of each table its foreign keys' ON UPDATE actions write, BEFORE
//! and AFTER, once each, as PostgreSQL 18.6 does; an UPDATE that leaves the
//! key as it was fires none. SPG fired them for ON DELETE actions only.

use spg_embedded::Database;
use spg_storage::Value;

fn one(db: &mut Database, sql: &str) -> String {
    let rows = db.query(sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    match &rows[0][0] {
        Value::Text(s) => s.to_string(),
        Value::Null => String::from("NULL"),
        other => spg_engine::eval::value_to_text(other),
    }
}

#[test]
fn a_moved_key_fires_the_written_childrens_statement_triggers() {
    let mut db = Database::open_in_memory();
    for sql in [
        "CREATE TABLE p (id int PRIMARY KEY, v int)",
        "CREATE TABLE c (pid int REFERENCES p ON UPDATE CASCADE, w int)",
        "CREATE TABLE c2 (pid int REFERENCES p ON UPDATE SET NULL)",
        "CREATE TABLE lg (s text)",
        "CREATE FUNCTION f() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
         INSERT INTO lg VALUES (TG_TABLE_NAME || ':' || TG_WHEN || ':' || TG_OP); RETURN NULL; END $$",
        "CREATE TRIGGER tb BEFORE UPDATE ON c FOR EACH STATEMENT EXECUTE FUNCTION f()",
        "CREATE TRIGGER ta AFTER UPDATE ON c FOR EACH STATEMENT EXECUTE FUNCTION f()",
        "CREATE TRIGGER tc2 AFTER UPDATE ON c2 FOR EACH STATEMENT EXECUTE FUNCTION f()",
        "INSERT INTO p VALUES (1, 1), (2, 2), (3, 3)",
        "INSERT INTO c VALUES (1, 0), (2, 0)",
        "INSERT INTO c2 VALUES (1)",
        "UPDATE p SET v = 5",
        "UPDATE p SET id = id",
    ] {
        db.execute(sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    assert_eq!(one(&mut db, "SELECT count(*) FROM lg"), "0");
    db.execute("UPDATE p SET id = id + 10").unwrap();
    assert_eq!(
        one(&mut db, "SELECT string_agg(s, ',' ORDER BY s) FROM lg"),
        "c2:AFTER:UPDATE,c:AFTER:UPDATE,c:BEFORE:UPDATE"
    );
    assert_eq!(
        one(
            &mut db,
            "SELECT string_agg(pid::text, ',' ORDER BY pid) FROM c"
        ),
        "11,12"
    );
    assert_eq!(
        one(&mut db, "SELECT count(*) FROM c2 WHERE pid IS NULL"),
        "1"
    );
}

#[test]
fn a_null_old_key_moves_nothing_and_fires_nothing() {
    let mut db = Database::open_in_memory();
    for sql in [
        "CREATE TABLE p2 (id int PRIMARY KEY, u int UNIQUE)",
        "CREATE TABLE c3 (pu int REFERENCES p2 (u) ON UPDATE CASCADE)",
        "CREATE TABLE lg (s text)",
        "CREATE FUNCTION f() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
         INSERT INTO lg VALUES (TG_TABLE_NAME); RETURN NULL; END $$",
        "CREATE TRIGGER t3 AFTER UPDATE ON c3 FOR EACH STATEMENT EXECUTE FUNCTION f()",
        "INSERT INTO p2 VALUES (1, NULL)",
        "UPDATE p2 SET u = 5",
    ] {
        db.execute(sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    assert_eq!(one(&mut db, "SELECT count(*) FROM lg"), "0");
    db.execute("UPDATE p2 SET u = 6").unwrap();
    assert_eq!(one(&mut db, "SELECT count(*) FROM lg"), "1");
}

#[test]
fn a_cascade_two_levels_deep_fires_the_grandchilds_statement_triggers() {
    let mut db = Database::open_in_memory();
    for sql in [
        "CREATE TABLE p (id int PRIMARY KEY)",
        "CREATE TABLE c (id int PRIMARY KEY, pid int REFERENCES p ON UPDATE CASCADE ON DELETE CASCADE)",
        "CREATE TABLE g (cid int REFERENCES c ON UPDATE CASCADE ON DELETE CASCADE)",
        "CREATE TABLE lg (s text)",
        "CREATE FUNCTION f() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
         INSERT INTO lg VALUES (TG_TABLE_NAME || ':' || TG_WHEN || ':' || TG_OP); RETURN NULL; END $$",
        "CREATE TRIGGER tg BEFORE UPDATE OR DELETE ON g FOR EACH STATEMENT EXECUTE FUNCTION f()",
        "CREATE TRIGGER tga AFTER UPDATE OR DELETE ON g FOR EACH STATEMENT EXECUTE FUNCTION f()",
        "INSERT INTO p VALUES (1), (2)",
        "INSERT INTO c VALUES (10, 1), (20, 2)",
        "INSERT INTO g VALUES (10), (20)",
        // c's own key does not move, so nothing reaches g
        "UPDATE p SET id = id + 100",
    ] {
        db.execute(sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    assert_eq!(one(&mut db, "SELECT count(*) FROM lg"), "0");
    db.execute("DELETE FROM p WHERE id = 101").unwrap();
    assert_eq!(
        one(&mut db, "SELECT string_agg(s, ',' ORDER BY s) FROM lg"),
        "g:AFTER:DELETE,g:BEFORE:DELETE"
    );
    assert_eq!(one(&mut db, "SELECT count(*) FROM g"), "1");
}

#[test]
fn a_cascaded_key_cascades_on_to_the_grandchild() {
    let mut db = Database::open_in_memory();
    for sql in [
        "CREATE TABLE p (id int PRIMARY KEY)",
        "CREATE TABLE c (id int PRIMARY KEY REFERENCES p ON UPDATE CASCADE)",
        "CREATE TABLE g (cid int REFERENCES c ON UPDATE CASCADE)",
        "CREATE TABLE lg (s text)",
        "CREATE FUNCTION f() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
         INSERT INTO lg VALUES (TG_TABLE_NAME || ':' || TG_WHEN); RETURN NULL; END $$",
        "CREATE TRIGGER tg BEFORE UPDATE ON g FOR EACH STATEMENT EXECUTE FUNCTION f()",
        "CREATE TRIGGER tga AFTER UPDATE ON g FOR EACH STATEMENT EXECUTE FUNCTION f()",
        "INSERT INTO p VALUES (1), (2)",
        "INSERT INTO c VALUES (1), (2)",
        "INSERT INTO g VALUES (1), (2)",
        "UPDATE p SET id = id + 100",
    ] {
        db.execute(sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    assert_eq!(
        one(
            &mut db,
            "SELECT string_agg(cid::text, ',' ORDER BY cid) FROM g"
        ),
        "101,102"
    );
    assert_eq!(
        one(&mut db, "SELECT string_agg(s, ',' ORDER BY s) FROM lg"),
        "g:AFTER,g:BEFORE"
    );
}

#[test]
fn a_self_referencing_key_cascades_and_stops() {
    let mut db = Database::open_in_memory();
    for sql in [
        "CREATE TABLE s (id int PRIMARY KEY, parent int REFERENCES s ON UPDATE CASCADE)",
        "INSERT INTO s VALUES (1, NULL), (2, 1), (3, 2)",
        "UPDATE s SET id = 10 WHERE id = 1",
        "UPDATE s SET id = 20 WHERE id = 2",
    ] {
        db.execute(sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    assert_eq!(
        one(
            &mut db,
            "SELECT string_agg(id || ':' || coalesce(parent::text, '-'), ',' ORDER BY id) FROM s"
        ),
        "3:20,10:-,20:10"
    );
}
