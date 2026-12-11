//! 9.2.0 — MySQL 9.7.4 lets DROP TABLE, ALTER TABLE DROP COLUMN and DROP
//! VIEW take what a view reads; the view stays, a read or write through it
//! answers 1356 (HY000), and it serves again once a relation of the name is
//! made again. A MySQL session does so for a view a MySQL client made, when
//! every view over it was made so too. A view a PostgreSQL client made, one
//! over a MySQL client's view, and every view 9.1.0 stored keep
//! PostgreSQL's refusal in either session; a PostgreSQL session refuses for
//! a MySQL client's view as well. The mark survives a crash and a
//! checkpoint.

use std::net::TcpStream;
use std::path::Path;

use crate::common;
use crate::e2e_comments_920::copy_dir;
use crate::e2e_mysqlwire_query::{auth_open_mode, err_of, exec_ok, query_rows};
use crate::e2e_table_locks_920::{connect, err_detail, ok, unique_dir};

fn invalid(view: &str) -> (u16, String, String) {
    let msg = format!(
        "View '{view}' references invalid table(s) or column(s) or function(s) or \
         definer/invoker of view lack rights to use them"
    );
    (1356, String::from("HY000"), msg)
}

fn rows(cells: &[&str]) -> Vec<Vec<Option<String>>> {
    cells.iter().map(|c| vec![Some(String::from(*c))]).collect()
}

/// A MySQL statement refused, with the views it names still reading.
fn refused(s: &mut TcpStream, sql: &str) {
    let (errno, _, msg) = err_of(s, sql);
    assert_ne!(errno, 0, "{sql} was not refused");
    assert_ne!(errno, 1356, "{sql}: {msg}");
}

fn spawn(dir: &Path) -> (common::ChildGuard, String, String) {
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .with_mysqlwire()
        .spawn();
    let pg = addrs.pgwire.expect("pgwire");
    (common::ChildGuard(raw), pg, addrs.mysqlwire.expect("mysql"))
}

/// The statements and answers of MySQL 9.7.4, measured.
#[test]
fn a_mysql_clients_view_is_left_invalid_by_a_mysql_drop() {
    let (_guard, _, my) = spawn(&unique_dir());
    let mut s = auth_open_mode(&my);
    exec_ok(&mut s, "create database da");
    exec_ok(&mut s, "use da");
    exec_ok(&mut s, "create table t (a int, b int)");
    exec_ok(&mut s, "insert into t values (1, 2)");
    exec_ok(&mut s, "create view v1 as select a, b from t");
    exec_ok(&mut s, "create view v2 as select a from v1");
    exec_ok(&mut s, "create view vb as select b from t");
    exec_ok(&mut s, "create view va as select a from t");

    exec_ok(&mut s, "alter table t drop column b");
    assert_eq!(query_rows(&mut s, "select * from va"), rows(&["1"]));
    assert_eq!(err_of(&mut s, "select * from vb"), invalid("da.vb"));
    assert_eq!(err_of(&mut s, "select * from v1"), invalid("da.v1"));
    exec_ok(&mut s, "insert into va values (5)");
    assert_eq!(
        query_rows(&mut s, "select a from t order by a"),
        rows(&["1", "5"])
    );

    exec_ok(&mut s, "drop table t");
    assert_eq!(err_of(&mut s, "select * from v2"), invalid("da.v2"));
    assert_eq!(err_of(&mut s, "select * from v1"), invalid("da.v1"));
    assert_eq!(
        err_of(&mut s, "insert into v1 (a) values (1)"),
        invalid("da.v1")
    );

    exec_ok(&mut s, "create table t (a int, b int)");
    assert_eq!(query_rows(&mut s, "select * from v1"), rows(&[]));
    assert_eq!(query_rows(&mut s, "select * from v2"), rows(&[]));

    exec_ok(&mut s, "drop view v1");
    assert_eq!(err_of(&mut s, "select * from v2"), invalid("da.v2"));
    exec_ok(&mut s, "create view v1 as select a, b from t");
    assert_eq!(query_rows(&mut s, "select * from v2"), rows(&[]));
}

/// A view a PostgreSQL client made holds a MySQL client's drop back, also
/// when it reads the table only through a MySQL client's view; and a
/// PostgreSQL session's drop is held back by a MySQL client's view.
#[test]
fn a_postgresql_clients_view_holds_every_drop_back() {
    let (_guard, pg, my) = spawn(&unique_dir());
    let mut p = connect(&pg);
    ok(&mut p, "CREATE TABLE pt (a int, b int)");
    ok(&mut p, "INSERT INTO pt VALUES (1, 2)");
    ok(&mut p, "CREATE VIEW pv AS SELECT a, b FROM pt");
    let mut s = auth_open_mode(&my);
    exec_ok(&mut s, "create table mt (a int, b int)");
    exec_ok(&mut s, "insert into mt values (3, 4)");
    exec_ok(&mut s, "create view mv as select a, b from mt");
    ok(&mut p, "CREATE VIEW pmv AS SELECT a, b FROM mv");

    refused(&mut s, "alter table pt drop column b");
    refused(&mut s, "drop table pt");
    refused(&mut s, "alter table mt drop column b");
    refused(&mut s, "drop table mt");
    refused(&mut s, "drop view mv");
    assert_eq!(ok(&mut p, "SELECT * FROM pv"), ["1|2"]);
    assert_eq!(ok(&mut p, "SELECT * FROM pmv"), ["3|4"]);

    // without the PostgreSQL client's view over it, only a PostgreSQL
    // session refuses
    ok(&mut p, "DROP VIEW pmv");
    for sql in ["ALTER TABLE mt DROP COLUMN b", "DROP TABLE mt"] {
        let (e, _) = err_detail(&mut p, sql);
        assert!(e.starts_with("2BP01 "), "{sql}: {e}");
    }
    assert_eq!(query_rows(&mut s, "select a from mv"), rows(&["3"]));
    exec_ok(&mut s, "drop table mt");
    assert_eq!(err_of(&mut s, "select * from mv"), invalid("spg.mv"));
}

/// Which client made a view survives a crash (the log replayed) and a
/// checkpoint (the image read).
#[test]
fn the_mark_survives_a_crash_and_a_checkpoint() {
    let dir = unique_dir();
    let (mut guard, mut pg, mut my) = spawn(&dir);
    let mut s = auth_open_mode(&my);
    for sql in [
        "create table t1 (a int, b int)",
        "create table t2 (a int, b int)",
        "create view v1 as select a, b from t1",
        "create view v2 as select a, b from t2",
    ] {
        exec_ok(&mut s, sql);
    }
    let mut p = connect(&pg);
    ok(&mut p, "CREATE TABLE pt (a int, b int)");
    ok(&mut p, "CREATE VIEW pv AS SELECT a, b FROM pt");
    for checkpoint in [false, true] {
        if checkpoint {
            ok(&mut connect(&pg), "CHECKPOINT");
        }
        let _ = guard.0.kill();
        let _ = guard.0.wait();
        (guard, pg, my) = spawn(&dir);
        let mut s = auth_open_mode(&my);
        refused(&mut s, "drop table pt");
        refused(&mut s, "alter table pt drop column b");
        if checkpoint {
            exec_ok(&mut s, "drop table t2");
            assert_eq!(err_of(&mut s, "select * from v2"), invalid("spg.v2"));
            assert_eq!(err_of(&mut s, "select * from v1"), invalid("spg.v1"));
        } else {
            exec_ok(&mut s, "alter table t1 drop column b");
            assert_eq!(err_of(&mut s, "select * from v1"), invalid("spg.v1"));
        }
    }
}

/// 9.1.0 stored the views a MySQL client made without the mark, checkpointed
/// and in its log; they keep PostgreSQL's refusal here, also once this
/// release's own log is replayed. What a MySQL client makes now is marked.
///
/// ```text
///   create table t (a int, b int);  insert into t values (1, 2);
///   create view v as select a, b from t;  create view v2 as select a from v;
///   create view vb as select b from t;
/// ```
#[test]
fn a_view_910_stored_keeps_postgresqls_refusal() {
    let fixtures =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../xtests/upgrade-fixtures/mysql-views");
    for case in ["910-ckpt", "910-wal"] {
        let dir = unique_dir();
        copy_dir(&fixtures.join(case), &dir);
        for round in ["opened", "replayed"] {
            let (guard, _, my) = spawn(&dir);
            let mut s = auth_open_mode(&my);
            for sql in ["drop table t", "alter table t drop column b", "drop view v"] {
                let (errno, _, msg) = err_of(&mut s, sql);
                assert!(errno != 0 && errno != 1356, "{case} {round} {sql}: {msg}");
            }
            let got = query_rows(&mut s, "select * from v2");
            assert_eq!(got, rows(&["1"]), "{case} {round}");
            if round == "opened" {
                exec_ok(&mut s, "create table n (a int)");
                exec_ok(&mut s, "create view nv as select a from n");
            }
            exec_ok(&mut s, "drop table n");
            assert_eq!(err_of(&mut s, "select * from nv"), invalid("spg.nv"));
            exec_ok(&mut s, "create table n (a int)");
            drop(guard);
        }
    }
}
