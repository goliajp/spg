//! 9.2.0 — BEFORE row triggers over the wire: a COPY row one fills in
//! passes NOT NULL and one it drops is not counted, an upsert's conflict
//! runs the UPDATE triggers, and replay after a crash comes back the same.

use crate::common;
use crate::e2e_copy_from_wire_round250::{copy_in, exec, first_cell, pg_connect, unique_dir};
use std::net::TcpStream;

#[test]
fn before_triggers_run_ahead_of_the_checks_and_replay_the_same() {
    let dir = unique_dir("before-trig");
    let db = dir.join("d.spgdb");
    let wal = dir.join("d.wal");
    let spawn = || {
        common::ServerBuilder::new()
            .arg_path(&db)
            .arg("-")
            .arg_path(&wal)
            .with_pgwire()
            .spawn()
    };
    let state = |s: &mut TcpStream| {
        first_cell(
            s,
            "SELECT string_agg(id || ':' || a, ',' ORDER BY id) FROM x",
        )
    };
    {
        let (raw, addrs) = spawn();
        let mut guard = common::ChildGuard(raw);
        let mut s = pg_connect(addrs.pgwire.as_ref().unwrap());
        for sql in [
            "CREATE TABLE x (id int PRIMARY KEY, a int NOT NULL CHECK (a > 0))",
            "CREATE FUNCTION fix() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
             NEW.a := abs(coalesce(NEW.a, 5)); IF NEW.a = 42 THEN RETURN NULL; END IF; \
             IF TG_OP = 'UPDATE' THEN NEW.a := NEW.a * 10; END IF; RETURN NEW; END $$",
            "CREATE TRIGGER fx BEFORE INSERT OR UPDATE ON x FOR EACH ROW EXECUTE FUNCTION fix()",
        ] {
            assert_eq!(exec(&mut s, sql), None, "{sql}");
        }
        assert_eq!(
            copy_in(&mut s, "COPY x FROM STDIN", "1\t\\N\n2\t-2\n3\t42\n").unwrap(),
            "COPY 2"
        );
        assert_eq!(
            exec(
                &mut s,
                "INSERT INTO x VALUES (2, 7) ON CONFLICT (id) DO UPDATE SET a = excluded.a"
            ),
            None
        );
        assert_eq!(state(&mut s), "1:5,2:70");
        let _ = guard.0.kill();
        let _ = guard.0.wait();
    }
    let (raw, addrs) = spawn();
    let _guard = common::ChildGuard(raw);
    let mut s = pg_connect(addrs.pgwire.as_ref().unwrap());
    assert_eq!(state(&mut s), "1:5,2:70");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A table with only AFTER UPDATE triggers: the upsert's update still fires
/// them, by whichever write path the server takes.
#[test]
fn an_upserts_update_fires_after_update_triggers() {
    let dir = unique_dir("upsert-after");
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let mut s = pg_connect(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE TABLE y (id int PRIMARY KEY, v int)",
        "CREATE TABLE ylog (msg text)",
        "CREATE FUNCTION yl() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
         INSERT INTO ylog VALUES (OLD.v || '>' || NEW.v); RETURN NULL; END $$",
        "CREATE TRIGGER ya AFTER UPDATE ON y FOR EACH ROW EXECUTE FUNCTION yl()",
        "INSERT INTO y VALUES (1, 1)",
        "INSERT INTO y VALUES (1, 2) ON CONFLICT (id) DO UPDATE SET v = excluded.v",
    ] {
        assert_eq!(exec(&mut s, sql), None, "{sql}");
    }
    assert_eq!(
        first_cell(&mut s, "SELECT string_agg(msg, ',') FROM ylog"),
        "1>2"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
