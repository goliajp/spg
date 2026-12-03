//! 9.2.0 — under MySQL, `SHOW CREATE TABLE otherdb.t` and `SHOW INDEX FROM
//! otherdb.t` (or `FROM t FROM otherdb`) show the table of database
//! `otherdb`, as MySQL 9.7.4 and 9.1.0 do; mysqldump and admin tools send
//! them for every table. 9.2 development looked in the session's database
//! instead: 1146 when it held no such table, its own table when it did.

use crate::e2e_mysqlwire_query::{auth_open_mode, err_of, exec_ok, query_rows, spawn};

fn cell(rows: &[Vec<Option<String>>], row: usize, col: usize) -> String {
    rows[row][col].clone().expect("a value")
}

#[test]
fn show_create_table_names_another_database() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "create database scdb1");
    exec_ok(&mut s, "create database scdb2 default character set latin1");
    exec_ok(&mut s, "use scdb1");
    exec_ok(
        &mut s,
        "create table scdb2.qq (a int primary key, s varchar(5), key ks (s))",
    );
    // a table made in another database takes that database's character set
    let want = "CREATE TABLE `qq` (\n  `a` int NOT NULL,\n  `s` varchar(5) DEFAULT NULL,\n  \
                PRIMARY KEY (`a`),\n  KEY `ks` (`s`)\n) ENGINE=InnoDB DEFAULT CHARSET=latin1";
    for sql in [
        "show create table scdb2.qq",
        "show create table `scdb2`.`qq`",
    ] {
        let rows = query_rows(&mut s, sql);
        assert_eq!(
            (cell(&rows, 0, 0), cell(&rows, 0, 1)),
            ("qq".into(), want.into()),
            "{sql}"
        );
    }
    for sql in [
        "show index from scdb2.qq",
        "show keys from scdb2.qq",
        "show index from qq from scdb2",
    ] {
        let rows = query_rows(&mut s, sql);
        let keys: Vec<(String, String, String)> = (0..rows.len())
            .map(|r| (cell(&rows, r, 0), cell(&rows, r, 2), cell(&rows, r, 4)))
            .collect();
        let want = [("qq", "PRIMARY", "a"), ("qq", "ks", "s")]
            .map(|(t, k, c)| (t.into(), k.into(), c.into()));
        assert_eq!(keys, want, "{sql}");
    }

    // the session's own qq is another table
    let (errno, _, msg) = err_of(&mut s, "show create table qq");
    assert_eq!(
        (errno, msg.as_str()),
        (1146, "Table 'scdb1.qq' doesn't exist")
    );
    exec_ok(&mut s, "create table qq (b int)");
    let rows = query_rows(&mut s, "show create table scdb2.qq");
    assert_eq!(cell(&rows, 0, 1), want);
    let rows = query_rows(&mut s, "show create table qq");
    assert!(cell(&rows, 0, 1).contains("`b` int"), "{rows:?}");
    assert_eq!(query_rows(&mut s, "show index from qq").len(), 0);

    let (errno, _, msg) = err_of(&mut s, "show create table scdb2.nosuch");
    assert_eq!(
        (errno, msg.as_str()),
        (1146, "Table 'scdb2.nosuch' doesn't exist")
    );
    let (errno, _, msg) = err_of(&mut s, "show create table nosuchdb.qq");
    assert_eq!((errno, msg.as_str()), (1049, "Unknown database 'nosuchdb'"));
}
