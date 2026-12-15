//! 9.2.0 — a MySQL trigger's body fires for the rows a PostgreSQL session
//! writes to its table, by INSERT, COPY and UPDATE, as it does for a MySQL
//! session's: read as MySQL reads it, under the `sql_mode` it was made in.
//! A PostgreSQL session has no `@v`, so it reads NULL. What it stored is
//! there after a crash.

use crate::e2e_copy_from_wire_round250::{copy_in, pg_connect};
use crate::e2e_mysqlwire_query::{auth_open_mode, exec_ok};
use crate::e2e_table_locks_920::{connect, ok, q, unique_dir};

#[test]
fn a_postgresql_session_fires_a_mysql_trigger() {
    let dir = unique_dir();
    let start = || {
        crate::common::ServerBuilder::new()
            .arg_path(&dir.join("d.spgdb"))
            .arg("-")
            .arg_path(&dir.join("d.wal"))
            .with_pgwire()
            .with_mysqlwire()
            .spawn()
    };
    let (mut child, addrs) = start();
    let mut my = auth_open_mode(&addrs.mysqlwire.unwrap());
    for sql in [
        "create table t (id int primary key, v varchar(40), n int, c int)",
        "set sql_mode = ''",
        "create trigger i before insert on t for each row \
         set new.v = concat(new.v, '/', @v is null, \"-\", 'a' = 'A'), new.n = 1 / 0, \
         new.c = connection_id()",
        "create trigger u before update on t for each row set new.v = concat(old.v, '>', new.v)",
        "set @v = 'mine'",
        "insert into t (id, v) values (1, 'my')",
    ] {
        exec_ok(&mut my, sql);
    }
    let addr = addrs.pgwire.unwrap();
    let mut pg = connect(&addr);
    ok(&mut pg, "INSERT INTO t VALUES (2, 'values', 9)");
    ok(&mut pg, "INSERT INTO t SELECT 3, 'select', 9");
    let copied = copy_in(
        &mut pg_connect(&addr),
        "COPY t (id, v, n) FROM STDIN",
        "4\tcopy\t9\n5\trows\t9\n",
    );
    assert_eq!(copied.as_deref(), Ok("COPY 2"));
    ok(&mut pg, "UPDATE t SET v = 'x' WHERE id = 5");
    let want = [
        "1|my/0-1|NULL",
        "2|values/1-1|NULL",
        "3|select/1-1|NULL",
        "4|copy/1-1|NULL",
        "5|rows/1-1>x|NULL",
    ];
    let read = "SELECT id, v, n FROM t ORDER BY id";
    assert_eq!(q(&mut pg, read).unwrap(), want);
    let ids = "SELECT id, c FROM t ORDER BY id";
    let wrote = q(&mut pg, ids).unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    let (child, addrs) = start();
    let _guard = crate::common::ChildGuard(child);
    let mut pg = connect(&addrs.pgwire.unwrap());
    assert_eq!(q(&mut pg, read).unwrap(), want);
    // the connection that fired it, not the one recovery runs in
    assert_eq!(q(&mut pg, ids).unwrap(), wrote);
}
