//! A connection that names a database which does not exist is refused,
//! as PostgreSQL refuses it, once the datadir's own database has a name.
//!
//! Every name used to reach the datadir's database, so two applications
//! connecting under names of their own shared one set of tables without
//! a word. The database now takes the name the server is started with
//! (`POSTGRES_DB`), else the name its first write was made under; until
//! then it is empty and any name is let in, as a deployment that never
//! named it expects. `DROP DATABASE` refuses a database other sessions
//! are in unless FORCE disconnects them. Refusals are PostgreSQL 18.6's.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::Child;
use std::time::Duration;

use crate::common;
use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_error_position_900::field;
use crate::e2e_table_locks_920::{msg, ok, unique_dir};

fn addr(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("addr")).unwrap()
}

/// A session on `db` (none: the startup packet names no database), or
/// the FATAL it is refused with as `CODE message`.
pub(crate) fn login(addr: &str, db: Option<&str>) -> Result<TcpStream, String> {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let mut body = 196_608_u32.to_be_bytes().to_vec();
    body.extend_from_slice(b"user\0postgres\0");
    if let Some(db) = db {
        body.extend_from_slice(format!("database\0{db}\0").as_bytes());
    }
    body.push(0);
    let mut framed = u32::try_from(body.len() + 4)
        .unwrap()
        .to_be_bytes()
        .to_vec();
    framed.extend_from_slice(&body);
    s.write_all(&framed).unwrap();
    loop {
        match msg(&mut s) {
            (b'Z', _) => return Ok(s),
            (b'E', body) => {
                let code = field(&body, b'C').unwrap_or_default();
                return Err(format!("{code} {}", field(&body, b'M').unwrap_or_default()));
            }
            _ => {}
        }
    }
}

fn refused(addr: &str, db: &str) -> String {
    login(addr, Some(db)).map(|_| ()).expect_err(db)
}

fn restart(dir: &Path, child: &mut Child, env: &[(&str, &str)]) {
    child.kill().unwrap();
    child.wait().unwrap();
    let mut b = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .env_remove("POSTGRES_DB");
    for (k, v) in env {
        b = b.env(*k, *v);
    }
    let (next, addrs) = b.spawn();
    std::fs::write(dir.join("addr"), addrs.pgwire.expect("pgwire")).unwrap();
    *child = next;
}

#[test]
fn the_first_write_names_the_database() {
    let dir = unique_dir();
    let (mut child, _s) = start(&dir);
    let a = addr(&dir);
    let mut other = login(&a, Some("other")).unwrap();
    // a write that is rolled back names nothing, nor one made under a
    // maintenance database's name or in a database CREATE DATABASE made
    for sql in ["begin", "create table gone (a int)", "rollback"] {
        ok(&mut other, sql);
    }
    let mut admin = login(&a, Some("postgres")).unwrap();
    ok(&mut admin, "create table early (a int)");
    ok(&mut admin, "create database made");
    ok(
        &mut login(&a, Some("made")).unwrap(),
        "create table m (a int)",
    );
    // a transaction committed after the name was given keeps it
    ok(&mut admin, "begin");
    ok(&mut admin, "create role late");
    // a row written into a table that was already there names it too
    let mut app = login(&a, Some("app")).unwrap();
    ok(&mut app, "insert into early values (1)");
    assert_eq!(refused(&a, "x"), "3D000 database \"x\" does not exist");
    for sql in ["create table t (a int)", "insert into t values (1)"] {
        ok(&mut app, sql);
    }
    ok(&mut admin, "commit");
    ok(&mut admin, "alter database app set work_mem = '7MB'");
    drop(admin);
    let check = |a: &str| {
        assert_eq!(
            refused(a, "other"),
            "3D000 database \"other\" does not exist"
        );
        assert_eq!(
            refused(a, "template0"),
            "55000 database \"template0\" is not currently accepting connections"
        );
        for db in [
            Some("app"),
            Some("postgres"),
            Some("template1"),
            Some("made"),
            Some(""),
            None,
        ] {
            let mut s = login(a, db).unwrap_or_else(|e| panic!("{db:?}: {e}"));
            let t = if db == Some("made") { "m" } else { "t" };
            let rows = if t == "m" { "0" } else { "1" };
            assert_eq!(
                one(&mut s, &format!("select count(*) from {t}")),
                rows,
                "{db:?}"
            );
        }
        let mut s = login(a, None).unwrap();
        assert_eq!(one(&mut s, "select current_database()"), "app");
        assert_eq!(
            one(&mut s, "select datname from pg_database where oid = 16384"),
            "app"
        );
    };
    check(&a);
    // named from the log, then from the image
    for checkpoint in [false, true] {
        if checkpoint {
            ok(&mut login(&addr(&dir), Some("app")).unwrap(), "checkpoint");
        }
        restart(&dir, &mut child, &[]);
        check(&addr(&dir));
    }
    // a name given by mistake is corrected from another database
    let a = addr(&dir);
    let mut app = login(&a, Some("app")).unwrap();
    assert_eq!(
        err(&mut app, "alter database app rename to app2"),
        "0A000 current database cannot be renamed"
    );
    let mut admin = login(&a, Some("postgres")).unwrap();
    assert_eq!(
        err(&mut admin, "alter database app rename to template1"),
        "42P04 database \"template1\" already exists"
    );
    assert_eq!(
        err(&mut admin, "alter database app rename to app2"),
        "55006 database \"app\" is being accessed by other users"
    );
    app.write_all(&[b'X', 0, 0, 0, 4]).unwrap();
    assert!(common::wait_until(Duration::from_secs(10), || {
        crate::e2e_table_locks_920::q(&mut admin, "alter database app rename to app2").is_ok()
    }));
    assert_eq!(refused(&a, "app"), "3D000 database \"app\" does not exist");
    let mut s = login(&a, Some("app2")).unwrap();
    assert_eq!(one(&mut s, "select count(*) from t"), "1");
    assert_eq!(one(&mut s, "show work_mem"), "7MB");
    restart(&dir, &mut child, &[]);
    assert_eq!(
        refused(&addr(&dir), "app"),
        "3D000 database \"app\" does not exist"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn postgres_db_names_the_database_once() {
    let dir = unique_dir();
    let (mut child, _s) = start(&dir);
    restart(&dir, &mut child, &[("POSTGRES_DB", "mailrs")]);
    assert_eq!(
        refused(&addr(&dir), "elsewhere"),
        "3D000 database \"elsewhere\" does not exist"
    );
    // kept without it, and not changed by another
    for env in [&[][..], &[("POSTGRES_DB", "zzz")][..]] {
        restart(&dir, &mut child, env);
        let a = addr(&dir);
        assert_eq!(refused(&a, "zzz"), "3D000 database \"zzz\" does not exist");
        let mut s = login(&a, Some("mailrs")).unwrap();
        assert_eq!(one(&mut s, "select current_database()"), "mailrs");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_database_in_use_is_dropped_only_with_force() {
    let dir = unique_dir();
    let (child, _s) = start(&dir);
    let _guard = common::ChildGuard(child);
    let a = addr(&dir);
    let mut admin = login(&a, Some("postgres")).unwrap();
    ok(&mut admin, "create database d1");
    let mut d1 = login(&a, Some("d1")).unwrap();
    ok(&mut d1, "create table x (a int)");
    let mut app = login(&a, Some("app")).unwrap();
    ok(&mut app, "create table t (a int)");
    let mut again = login(&a, Some("d1")).unwrap();
    let (e, detail) = crate::e2e_table_locks_920::err_detail(&mut admin, "drop database d1");
    assert_eq!(
        (e.as_str(), detail.as_str()),
        (
            "55006 database \"d1\" is being accessed by other users",
            "There are 2 other sessions using the database."
        )
    );
    again.write_all(&[b'X', 0, 0, 0, 4]).unwrap();
    assert!(common::wait_until(Duration::from_secs(10), || {
        let (_, detail) = crate::e2e_table_locks_920::err_detail(&mut admin, "drop database d1");
        detail == "There is 1 other session using the database."
    }));
    assert_eq!(
        err(&mut admin, "drop database d1 with (nope)"),
        "42601 syntax error at or near \"nope\""
    );
    ok(&mut admin, "drop database d1 with (force)");
    assert!(common::wait_until(Duration::from_secs(10), || {
        one(
            &mut admin,
            "select count(*) from pg_stat_activity where datname = 'd1'",
        ) == "0"
    }));
    let mut rest = Vec::new();
    assert!(
        d1.read_to_end(&mut rest)
            .is_ok_and(|_| !rest.contains(&b'Z'))
    );
    assert_eq!(refused(&a, "d1"), "3D000 database \"d1\" does not exist");
    ok(&mut admin, "drop database if exists d1 (force)");
    // the datadir's own database is not dropped with its data
    assert_eq!(
        err(&mut admin, "drop database app"),
        "0A000 database \"app\" holds this server's own data and cannot be dropped"
    );
}

#[test]
fn a_mysql_session_names_no_database() {
    let dir = unique_dir();
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_pgwire()
        .with_mysqlwire()
        .spawn();
    let _guard = common::ChildGuard(child);
    let a = addrs.pgwire.expect("pgwire");
    let my_addr = addrs.mysqlwire.expect("mysql");
    let mut my = crate::e2e_mysqlwire_query::auth_open_mode_with_db(&my_addr, "mydb");
    crate::e2e_mysqlwire_query::exec_ok(&mut my, "create table m (a int)");
    let mut app = login(&a, Some("app")).unwrap();
    ok(&mut app, "create table t (a int)");
    assert_eq!(
        refused(&a, "mydb"),
        "3D000 database \"mydb\" does not exist"
    );
}
