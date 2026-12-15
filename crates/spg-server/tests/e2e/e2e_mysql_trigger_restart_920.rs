//! 9.2.0 — a MySQL trigger that sets NEW's columns is still there after a
//! crash, whether the log or a checkpoint holds it: it fires as before and
//! SHOW CREATE TRIGGER gives the same row.

use std::net::TcpStream;

use crate::e2e_mysqlwire_query::{auth_open_mode, err_of, exec_ok, query_rows};
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

fn start(dir: &std::path::Path) -> (std::process::Child, String, TcpStream) {
    let (child, addrs) = crate::common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .with_mysqlwire()
        .spawn();
    let s = auth_open_mode(&addrs.mysqlwire.unwrap());
    (child, addrs.pgwire.unwrap(), s)
}

fn crashed_and_back(checkpoint: bool) {
    let dir = unique_dir();
    let (mut child, pg, mut s) = start(&dir);
    exec_ok(
        &mut s,
        "create table t (id int primary key, a int, b varchar(20))",
    );
    exec_ok(
        &mut s,
        "create trigger rt before insert on t for each row \
         begin set new.b = concat('r', new.a); set new.a = new.a + 1; end",
    );
    exec_ok(&mut s, "insert into t (id, a) values (1, 5)");
    if checkpoint {
        ok(&mut connect(&pg), "CHECKPOINT");
        assert!(dir.join("d.spgdb").exists());
    }
    // a table with no key is logged by statement: its trigger's reads are the statement's
    for sql in [
        "create table k (n int, v varchar(9), u datetime)",
        "set @v = 'mine', sql_mode = 'ANSI_QUOTES'",
        "create trigger kt before insert on k for each row set new.\"v\" = @v, new.u = now()",
        "insert into k (n) values (1)",
    ] {
        exec_ok(&mut s, sql);
    }
    let kept = query_rows(&mut s, "select n, v, u from k");
    assert_eq!(kept[0][1].as_deref(), Some("mine"));
    let shown = query_rows(&mut s, "show create trigger rt");
    child.kill().unwrap();
    child.wait().unwrap();
    let (child, _, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    exec_ok(&mut s, "insert into t (id, a) values (2, 7)");
    let some = |v: &[&str]| v.iter().map(|x| Some(String::from(*x))).collect::<Vec<_>>();
    assert_eq!(
        query_rows(&mut s, "select id, a, b from t order by id"),
        [some(&["1", "6", "r5"]), some(&["2", "8", "r7"])]
    );
    assert_eq!(query_rows(&mut s, "select n, v, u from k"), kept);
    exec_ok(&mut s, "insert into k (n) values (2)");
    assert_eq!(query_rows(&mut s, "show create trigger rt"), shown);
    assert_eq!(
        shown[0][2].as_deref(),
        Some(
            "CREATE DEFINER=`anyone`@`%` TRIGGER `rt` BEFORE INSERT ON `t` FOR EACH ROW \
             begin set new.b = concat('r', new.a); set new.a = new.a + 1; end"
        )
    );
}

#[test]
fn a_mysql_trigger_survives_a_crash_from_the_log() {
    crashed_and_back(false);
}

#[test]
fn a_mysql_trigger_survives_a_crash_from_a_checkpoint() {
    crashed_and_back(true);
}

#[test]
fn a_refused_mysql_trigger_has_mysqls_errno() {
    let (child, _, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    exec_ok(&mut s, "create table t (id int primary key, a int)");
    exec_ok(&mut s, "create view vz as select * from t");
    exec_ok(
        &mut s,
        "create trigger made before insert on t for each row set new.a = 1",
    );
    for (sql, errno, state) in [
        (
            "create trigger made before insert on t for each row set new.a = 1",
            1359,
            "HY000",
        ),
        ("drop trigger nosuch", 1360, "HY000"),
        ("show create trigger nosuch", 1360, "HY000"),
        (
            "create trigger x after insert on t for each row set new.a = 1",
            1362,
            "HY000",
        ),
        (
            "create trigger x before update on t for each row set old.a = 1",
            1362,
            "HY000",
        ),
        (
            "create trigger x before delete on t for each row set new.a = 1",
            1363,
            "HY000",
        ),
        (
            "create trigger x before insert on t for each row set new.zz = 1",
            1054,
            "42S22",
        ),
        (
            "create trigger x before insert on t for each row set foo.a = 1",
            1193,
            "HY000",
        ),
        (
            "create trigger x before insert on vz for each row set new.a = 1",
            1347,
            "HY000",
        ),
        (
            "create trigger x before insert on t for each row begin set new.a = 1 end",
            1064,
            "42000",
        ),
        ("show triggers in nosuchdb", 1049, "42000"),
    ] {
        let (n, st, msg) = err_of(&mut s, sql);
        assert_eq!((n, st.as_str()), (errno, state), "{sql}: {msg}");
    }
}
