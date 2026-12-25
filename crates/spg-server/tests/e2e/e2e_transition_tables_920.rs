//! 9.2.0 — a COPY's transition table holds all its rows, for its statement
//! trigger and each row trigger alike, and replay after a crash fires them
//! the same; what a trigger wrote from the rows of any other statement is
//! there after a crash too.

use crate::common;
use crate::e2e_copy_from_wire_round250::{copy_in, exec, first_cell, pg_connect, unique_dir};

#[test]
fn a_copys_transition_table_holds_all_its_rows_and_replays_the_same() {
    let dir = unique_dir("transition");
    let spawn = || {
        common::ServerBuilder::new()
            .arg_path(&dir.join("d.spgdb"))
            .arg("-")
            .arg_path(&dir.join("d.wal"))
            .with_pgwire()
            .spawn()
    };
    let log = "SELECT string_agg(msg, ',' ORDER BY msg) FROM log";
    let want = "ROW:3:60,ROW:3:60,ROW:3:60,STATEMENT:3:60";
    {
        let (raw, addrs) = spawn();
        let mut guard = common::ChildGuard(raw);
        let mut s = pg_connect(addrs.pgwire.as_ref().unwrap());
        for sql in [
            "CREATE TABLE w (id int, v int)",
            "CREATE TABLE log (msg text)",
            "CREATE FUNCTION fi() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
             INSERT INTO log SELECT TG_LEVEL || ':' || count(*) || ':' || coalesce(sum(v), 0) \
             FROM nt; RETURN NULL; END $$",
            "CREATE TRIGGER ts AFTER INSERT ON w REFERENCING NEW TABLE AS nt \
             FOR EACH STATEMENT EXECUTE FUNCTION fi()",
            "CREATE TRIGGER tr AFTER INSERT ON w REFERENCING NEW TABLE AS nt \
             FOR EACH ROW EXECUTE FUNCTION fi()",
        ] {
            assert_eq!(exec(&mut s, sql), None, "{sql}");
        }
        let copied = copy_in(&mut s, "COPY w FROM STDIN", "1\t10\n2\t20\n3\t30\n");
        assert_eq!(copied.unwrap(), "COPY 3");
        assert_eq!(first_cell(&mut s, log), want);
        let _ = guard.0.kill();
        let _ = guard.0.wait();
    }
    let (raw, addrs) = spawn();
    let _guard = common::ChildGuard(raw);
    let mut s = pg_connect(addrs.pgwire.as_ref().unwrap());
    assert_eq!(first_cell(&mut s, log), want);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn what_triggers_wrote_from_their_rows_is_there_after_a_crash() {
    let dir = unique_dir("transition-kinds");
    let spawn = || {
        common::ServerBuilder::new()
            .arg_path(&dir.join("d.spgdb"))
            .arg("-")
            .arg_path(&dir.join("d.wal"))
            .with_pgwire()
            .spawn()
    };
    // as PostgreSQL 18.6 leaves them
    let state = [
        (
            "SELECT string_agg(msg, ' ' ORDER BY n) FROM log",
            "u:1=10>11,2=20>21 i:3,4 u:2=21>210 u:3=3>4 d:1,4 cd:7=1,8=1",
        ),
        (
            "SELECT string_agg(id || ':' || v, ',' ORDER BY id) FROM t",
            "2:210,3:4",
        ),
        ("SELECT count(*)::text FROM c", "0"),
        ("SELECT id::text FROM t WHERE v = 210", "2"),
    ];
    {
        let (raw, addrs) = spawn();
        let mut guard = common::ChildGuard(raw);
        let mut s = pg_connect(addrs.pgwire.as_ref().unwrap());
        for sql in [
            "CREATE TABLE t (id int PRIMARY KEY, v int)",
            "CREATE INDEX t_v ON t (v)",
            "CREATE TABLE c (id int PRIMARY KEY, t int REFERENCES t ON DELETE CASCADE)",
            "CREATE TABLE log (n serial, msg text)",
            "INSERT INTO t VALUES (1, 10), (2, 20)",
            "INSERT INTO c VALUES (7, 1), (8, 1)",
            "CREATE FUNCTION fu() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
             INSERT INTO log (msg) SELECT 'u:' || string_agg(id || '=' || o.v || '>' || n.v, \
             ',' ORDER BY id) FROM ot o JOIN nt n USING (id); RETURN NULL; END $$",
            "CREATE FUNCTION fi() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
             INSERT INTO log (msg) SELECT 'i:' || string_agg(id::text, ',' ORDER BY id) \
             FROM nt; RETURN NULL; END $$",
            "CREATE FUNCTION fd() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
             INSERT INTO log (msg) SELECT 'd:' || string_agg(id::text, ',' ORDER BY id) \
             FROM ot; RETURN NULL; END $$",
            "CREATE FUNCTION fc() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
             INSERT INTO log (msg) SELECT 'cd:' || string_agg(id || '=' || t, ',' ORDER BY id) \
             FROM ot; RETURN NULL; END $$",
            "CREATE TRIGGER u AFTER UPDATE ON t REFERENCING OLD TABLE AS ot NEW TABLE AS nt \
             FOR EACH STATEMENT EXECUTE FUNCTION fu()",
            "UPDATE t SET v = v + 1",
            "CREATE TRIGGER i AFTER INSERT ON t REFERENCING NEW TABLE AS nt \
             FOR EACH STATEMENT EXECUTE FUNCTION fi()",
            "CREATE TRIGGER d AFTER DELETE ON t REFERENCING OLD TABLE AS ot \
             FOR EACH STATEMENT EXECUTE FUNCTION fd()",
            "CREATE TRIGGER c AFTER DELETE ON c REFERENCING OLD TABLE AS ot \
             FOR EACH STATEMENT EXECUTE FUNCTION fc()",
            "BEGIN",
            "INSERT INTO t VALUES (3, 3), (4, 4)",
            "UPDATE t SET v = 210 WHERE id = 2",
            "SAVEPOINT s",
            "UPDATE t SET v = 0",
            "ROLLBACK TO s",
            "UPDATE t SET v = v + 1 WHERE id = 3",
            "COMMIT",
            "DELETE FROM t WHERE id IN (1, 4)",
        ] {
            assert_eq!(exec(&mut s, sql), None, "{sql}");
        }
        for (sql, want) in state {
            assert_eq!(first_cell(&mut s, sql), want, "{sql}");
        }
        let _ = guard.0.kill();
        let _ = guard.0.wait();
    }
    let (raw, addrs) = spawn();
    let _guard = common::ChildGuard(raw);
    let mut s = pg_connect(addrs.pgwire.as_ref().unwrap());
    for (sql, want) in state {
        assert_eq!(first_cell(&mut s, sql), want, "after the crash: {sql}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A BEFORE trigger of a COPY's row changes the table again: the statement
/// and the row triggers of that change both read its rows.
#[test]
fn a_body_changing_the_table_a_copy_fills_leaves_the_rows_to_every_trigger() {
    let dir = unique_dir("transition-copy-body");
    let raw = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_pgwire()
        .spawn();
    let (raw, addrs) = raw;
    let _guard = common::ChildGuard(raw);
    let mut s = pg_connect(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE TABLE t (id int, v int)",
        "CREATE TABLE log (msg text)",
        "INSERT INTO t VALUES (1, 10), (2, 20)",
        "CREATE FUNCTION b() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
         IF NEW.id = 3 THEN DELETE FROM t WHERE v = NEW.v; \
         ELSE UPDATE t SET v = 21 WHERE v = NEW.v; END IF; RETURN NEW; END $$",
        "CREATE FUNCTION d() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
         INSERT INTO log SELECT 'd ' || TG_LEVEL || coalesce(' ' || OLD.v, '') || ':' \
         || string_agg(v::text, ',') FROM ot; RETURN NULL; END $$",
        "CREATE FUNCTION u() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
         INSERT INTO log SELECT 'u ' || TG_LEVEL || coalesce(' ' || OLD.v || '>' || NEW.v, '') \
         || ':' || o.v || '>' || n.v FROM ot o JOIN nt n USING (id); RETURN NULL; END $$",
        "CREATE TRIGGER b BEFORE INSERT ON t FOR EACH ROW EXECUTE FUNCTION b()",
        "CREATE TRIGGER ds AFTER DELETE ON t REFERENCING OLD TABLE AS ot \
         FOR EACH STATEMENT EXECUTE FUNCTION d()",
        "CREATE TRIGGER dr AFTER DELETE ON t REFERENCING OLD TABLE AS ot \
         FOR EACH ROW EXECUTE FUNCTION d()",
        "CREATE TRIGGER us AFTER UPDATE ON t REFERENCING OLD TABLE AS ot NEW TABLE AS nt \
         FOR EACH STATEMENT EXECUTE FUNCTION u()",
        "CREATE TRIGGER ur AFTER UPDATE ON t REFERENCING OLD TABLE AS ot NEW TABLE AS nt \
         FOR EACH ROW WHEN (NEW.v = 21) EXECUTE FUNCTION u()",
    ] {
        assert_eq!(exec(&mut s, sql), None, "{sql}");
    }
    let log = "SELECT string_agg(msg, ' / ' ORDER BY msg) FROM log";
    // as PostgreSQL 18.6 leaves them
    for (row, want) in [
        ("3\t10\n", "d ROW 10:10 / d STATEMENT:10"),
        ("4\t20\n", "u ROW 20>21:20>21 / u STATEMENT:20>21"),
    ] {
        assert_eq!(copy_in(&mut s, "COPY t FROM STDIN", row).unwrap(), "COPY 1");
        assert_eq!(first_cell(&mut s, log), want);
        assert_eq!(exec(&mut s, "TRUNCATE log"), None);
    }
    let _ = std::fs::remove_dir_all(&dir);
}
