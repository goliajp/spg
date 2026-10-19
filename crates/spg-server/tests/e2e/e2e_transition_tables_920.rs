//! 9.2.0 — a COPY's transition table holds all its rows, for its statement
//! trigger and each row trigger alike, and replay after a crash fires them
//! the same.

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
