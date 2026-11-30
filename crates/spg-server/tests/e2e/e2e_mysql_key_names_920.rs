//! 9.2.0 — under MySQL a key declared without a name is named as MySQL
//! 9.7.2 names it: by its first column, then `_2`, `_3`, … past every name
//! before it, in CREATE TABLE as in ALTER TABLE. SPG used PostgreSQL's
//! `t_s_key` / `t_n_idx`. A KEY's index is not taken for the PRIMARY KEY
//! later added over its column, which hid it. SHOW INDEX lists the keys in
//! the order MySQL's last DDL on the table sorted them, across a restart.
//! RENAME INDEX renames a UNIQUE a constraint keeps, as MySQL does.

use crate::common;
use crate::e2e_mysqlwire_query::{
    auth_open_mode, auth_open_mode_with_db, err_of, exec_ok, query_rows, query_scalar, spawn,
};

fn keys(s: &mut std::net::TcpStream, table: &str) -> Vec<String> {
    let rows = query_rows(s, &format!("show index from {table}"));
    let mut out: Vec<String> = Vec::new();
    for row in rows {
        let (non_unique, key) = (row[1].clone().unwrap(), row[2].clone().unwrap());
        let entry = format!("{key}:{non_unique}");
        if out.last() != Some(&entry) {
            out.push(entry);
        }
    }
    out
}

#[test]
fn an_unnamed_mysql_key_is_named_as_mysql_names_it() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    for sql in [
        "create table t (id int, s varchar(20), n int, unique (s), key (n), unique (s, n), \
         unique key (n, id))",
        "alter table t add unique (s)",
        "alter table t add index (s)",
        "alter table t add unique (id)",
        "create table u (id int unique, s varchar(20) unique)",
        "alter table u add unique (s)",
        "create table w (a int, unique (a), unique (a), primary key (a))",
        "create table x (a int, c int, key (c))",
        "alter table x add primary key (c)",
        "create table t2 (id int, s varchar(20), n int)",
        "alter table t2 add unique (s)",
        "alter table t2 add unique (s)",
        "alter table t2 add unique key (s, n)",
        "alter table t2 add unique (n)",
        "alter table t2 add index (n)",
    ] {
        exec_ok(&mut s, sql);
    }
    assert_eq!(
        keys(&mut s, "t"),
        ["s:0", "s_2:0", "n_2:0", "s_3:0", "id:0", "n:1", "s_4:1"]
    );
    assert_eq!(keys(&mut s, "u"), ["id:0", "s:0", "s_2:0"]);
    assert_eq!(keys(&mut s, "w"), ["PRIMARY:0", "a:0", "a_2:0"]);
    assert_eq!(keys(&mut s, "x"), ["PRIMARY:0", "c:1"]);
    assert_eq!(
        keys(&mut s, "t2"),
        ["s:0", "s_2:0", "s_3:0", "n:0", "n_2:1"]
    );
}

fn order(s: &mut std::net::TcpStream, table: &str) -> String {
    let named = keys(s, table)
        .into_iter()
        .map(|k| k.split(':').next().unwrap().to_owned());
    named.collect::<Vec<_>>().join(",")
}

/// The orders are MySQL 9.7's: the keys a table had keep their order ahead of
/// the statement's own, and a key over a column only a later PRIMARY KEY
/// makes NOT NULL sorts as nullable until the next DDL.
#[test]
fn mysql_lists_keys_in_the_order_its_last_ddl_sorted_them() {
    let dir = crate::e2e_table_locks_920::unique_dir();
    let spawn = || {
        let (raw, addrs) = common::ServerBuilder::new()
            .arg_path(&dir.join("d.spgdb"))
            .with_pgwire()
            .with_mysqlwire()
            .spawn();
        (common::ChildGuard(raw), addrs)
    };
    let (mut guard, mut addrs) = spawn();
    let mut s = auth_open_mode_with_db(&addrs.mysqlwire.clone().expect("mysql"), "app");
    for sql in [
        "create table x (a int, b int not null, c int, key (c), unique (a), unique (b))",
        "create unique index ux on x (c)",
        "alter table x add unique (a, c)",
        "create index kx on x (a)",
        "alter table x add primary key (c)",
        "create table y (a int, b int, d varchar(10) not null, unique (a), unique (b), \
         key (a), unique (d(3)), unique (d), primary key (b))",
        "create table y2 (a int, b int, primary key (b), unique (b), unique (a))",
        "create table y3 (a int, b int, x int not null, unique (a), unique (b, x))",
        "alter table y3 add primary key (b), add unique (b)",
        "create table r1 (x int, unique (b), b int primary key, a int not null, unique (a))",
        "create table r3 (x int, a int not null, unique (b), unique (a), b int, primary key (b))",
        "drop index b on r3",
        "create table g (a int, t text, fulltext key (t), key (a))",
        "create table p (d varchar(10) not null, unique (d(3)))",
        "alter table p add unique (d)",
    ] {
        exec_ok(&mut s, sql);
    }
    let want = [
        ("x", "PRIMARY,b,a,ux,a_2,c,kx"),
        ("y", "PRIMARY,d_2,d,a,b,a_2"),
        ("y2", "PRIMARY,b,a"),
        ("y3", "PRIMARY,b_2,a,b"),
        ("r1", "PRIMARY,b,a"),
        ("r3", "PRIMARY,a"),
        ("p", "d_2,d"),
    ];
    for (t, order_of) in want {
        assert_eq!(order(&mut s, t), order_of, "{t}");
    }
    assert!(
        order(&mut s, "g").starts_with("a,"),
        "a full-text key comes last"
    );
    for checkpoint in [false, true] {
        if checkpoint {
            let mut p = crate::e2e_table_locks_920::connect(&addrs.pgwire.clone().expect("pg"));
            crate::e2e_table_locks_920::ok(&mut p, "CHECKPOINT");
        }
        let _ = guard.0.kill();
        let _ = guard.0.wait();
        (guard, addrs) = spawn();
        s = auth_open_mode_with_db(&addrs.mysqlwire.clone().expect("mysql"), "app");
        assert_eq!(order(&mut s, "x"), want[0].1, "checkpoint {checkpoint}");
    }
    // the next DDL sorts ux, over a column the primary key made NOT NULL, ahead of a
    exec_ok(&mut s, "create index k2 on x (b)");
    assert_eq!(order(&mut s, "x"), "PRIMARY,b,ux,a,a_2,c,kx,k2");
    // a renamed key keeps its place; a DROP INDEX sorts the rest again
    exec_ok(&mut s, "alter table x rename index c to c9");
    assert_eq!(order(&mut s, "x"), "PRIMARY,b,ux,a,a_2,c9,kx,k2");
    exec_ok(&mut s, "drop index b_2 on y3");
    assert_eq!(order(&mut s, "y3"), "PRIMARY,b,a");
}

/// The answers are MySQL 9.7's: SPG found only a plain KEY by its name and
/// answered 1176 for a UNIQUE, and took `PRIMARY` for a key's name.
#[test]
fn rename_index_renames_a_unique_key_as_mysql_does() {
    let dir = crate::e2e_table_locks_920::unique_dir();
    let spawn = || {
        let (raw, addrs) = common::ServerBuilder::new()
            .arg_path(&dir.join("d.spgdb"))
            .with_mysqlwire()
            .spawn();
        (common::ChildGuard(raw), addrs)
    };
    let (mut guard, addrs) = spawn();
    let mut s = auth_open_mode_with_db(&addrs.mysqlwire.clone().expect("mysql"), "app");
    exec_ok(
        &mut s,
        "create table ri (id int primary key, a int, b int, c int, unique (a), key kb (b), \
         unique key uc (c), unique (a, b))",
    );
    for sql in [
        "alter table ri rename index a to a9",
        "alter table ri rename key A9 to a8",
        "alter table ri rename index uc to UC",
        "alter table ri rename index a_2 to a8x, rename index kb to kb2",
    ] {
        exec_ok(&mut s, sql);
    }
    for (sql, errno, msg) in [
        (
            "alter table ri rename index PRIMARY to p2",
            1064,
            "near 'PRIMARY to p2'",
        ),
        (
            "alter table ri rename index a8 to PRIMARY",
            1064,
            "near 'PRIMARY'",
        ),
        (
            "alter table ri rename index a8 to KB2",
            1061,
            "Duplicate key name 'KB2'",
        ),
        (
            "alter table ri rename index ZZ to y",
            1176,
            "Key 'ZZ' doesn't exist in table 'ri'",
        ),
    ] {
        let (got, _, text) = err_of(&mut s, sql);
        assert_eq!(got, errno, "{sql}: {text}");
        assert!(text.contains(msg), "{sql}: {text}");
    }
    let want = "PRIMARY,a8,UC,a8x,kb2";
    assert_eq!(order(&mut s, "ri"), want);
    let _ = guard.0.kill();
    let _ = guard.0.wait();
    let (_guard, addrs) = spawn();
    let mut s = auth_open_mode_with_db(&addrs.mysqlwire.clone().expect("mysql"), "app");
    assert_eq!(order(&mut s, "ri"), want, "after a restart");
    exec_ok(&mut s, "insert into ri values (1, 1, 1, 1)");
    let (errno, _, text) = err_of(&mut s, "insert into ri values (2, 1, 2, 2)");
    assert_eq!(
        (errno, text.as_str()),
        (1062, "Duplicate entry '1' for key 'ri.a8'")
    );
    let constraints = "select group_concat(constraint_name order by constraint_name) \
        from information_schema.table_constraints where table_name = 'ri'";
    assert_eq!(query_scalar(&mut s, constraints), "a8,a8x,PRIMARY,UC");
    // the old name is free again; a name in another case is not
    exec_ok(&mut s, "alter table ri add unique key a (c)");
    assert_eq!(err_of(&mut s, "create index uc on ri (b)").0, 1061);
    assert_eq!(order(&mut s, "ri"), "PRIMARY,a8,UC,a8x,a,kb2");
}

/// MySQL reports the first row of a batch that breaks a key, and of that
/// row's keys the first in SHOW INDEX order: a UNIQUE over a NOT NULL column
/// before one over a nullable column, whatever was made first.
#[test]
fn mysql_reports_the_first_broken_row_and_key() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    for sql in [
        "create table pr (a int primary key, b int unique, c int)",
        "create unique index pr_c on pr (c)",
        "insert into pr values (1, 1, 1), (2, 2, 2)",
        "create table q3 (a int, b int not null, c int, unique (c), unique (b))",
        "create unique index q3_a on q3 (a)",
        "insert into q3 values (1, 1, 1)",
        "create table z (a int, b int, unique (b))",
        "alter table z add primary key (b)",
        "insert into z values (1, 1)",
    ] {
        exec_ok(&mut s, sql);
    }
    for (sql, msg) in [
        (
            "insert into pr values (5, 1, 5), (1, 9, 9)",
            "Duplicate entry '1' for key 'pr.b'",
        ),
        (
            "insert into pr values (6, 6, 1), (7, 1, 7)",
            "Duplicate entry '1' for key 'pr.pr_c'",
        ),
        (
            "insert into pr values (1, 1, 1)",
            "Duplicate entry '1' for key 'pr.PRIMARY'",
        ),
        (
            "insert into pr values (8, 8, 2), (9, 9, 9), (9, 9, 9)",
            "Duplicate entry '2' for key 'pr.pr_c'",
        ),
        (
            "insert into q3 values (1, 1, 1)",
            "Duplicate entry '1' for key 'q3.b'",
        ),
        (
            "insert into z values (1, 1)",
            "Duplicate entry '1' for key 'z.PRIMARY'",
        ),
        ("insert into pr values (3, 3, 3)", ""),
        (
            "update pr set a = 1, b = 1, c = 1 where a = 3",
            "Duplicate entry '1' for key 'pr.PRIMARY'",
        ),
        ("insert into q3 values (2, 2, 2)", ""),
        (
            "update q3 set a = 1, b = 1, c = 1 where a = 2",
            "Duplicate entry '1' for key 'q3.b'",
        ),
        ("insert into z values (2, 2)", ""),
        (
            "update z set b = 1 where b = 2",
            "Duplicate entry '1' for key 'z.PRIMARY'",
        ),
    ] {
        // a row the next UPDATE collides with
        if msg.is_empty() {
            exec_ok(&mut s, sql);
            continue;
        }
        let (errno, _, text) = err_of(&mut s, sql);
        assert_eq!((errno, text.as_str()), (1062, msg), "{sql}");
    }
}

/// `CREATE TABLE … LIKE` copies every key, a KEY over the column a primary
/// key added later covers included; SPG copied the constraints alone there.
#[test]
fn like_copies_every_key() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    for sql in [
        "create table x (a int, b int not null, c int, key (c), unique (a), unique (b))",
        "create unique index ux on x (c)",
        "alter table x add unique (a, c)",
        "create index kx on x (a)",
        "alter table x add primary key (c)",
        "create table x2 like x",
    ] {
        exec_ok(&mut s, sql);
    }
    assert_eq!(order(&mut s, "x2"), "PRIMARY,b,ux,a,a_2,c,kx");
    // SHOW CREATE TABLE lists them in the same order
    assert_eq!(created_order(&mut s, "x"), "PRIMARY,b,a,ux,a_2,c,kx");
    assert_eq!(created_order(&mut s, "x2"), order(&mut s, "x2"));
}

fn created_order(s: &mut std::net::TcpStream, table: &str) -> String {
    let rows = query_rows(s, &format!("show create table {table}"));
    let ddl = rows[0][1].clone().unwrap();
    let keys = ddl.lines().filter_map(|l| {
        let l = l.trim_start();
        if l.starts_with("PRIMARY KEY") {
            return Some("PRIMARY".to_owned());
        }
        let named = l
            .strip_prefix("UNIQUE KEY `")
            .or_else(|| l.strip_prefix("KEY `"))
            .or_else(|| l.strip_prefix("FULLTEXT KEY `"))?;
        Some(named.split('`').next().unwrap().to_owned())
    });
    keys.collect::<Vec<_>>().join(",")
}

/// MySQL's FULLTEXT: KEY / INDEX is optional after it, CREATE FULLTEXT INDEX
/// and ALTER TABLE … ADD FULLTEXT make one, an unnamed one is named for its
/// column, SHOW INDEX reports it as FULLTEXT with no collation, SHOW CREATE
/// TABLE as a FULLTEXT KEY after the other keys, and LIKE copies it. The
/// answers are MySQL 9.7's; SPG refused four of the spellings with 1064,
/// named the key `f1_t_ftidx`, reported it a BTREE, and LIKE refused it.
#[test]
fn fulltext_keys_as_mysql_has_them() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    for sql in [
        "create table f1 (a int, t text, fulltext key (t))",
        "create table f4 (a int, t text, fulltext ft (t))",
        "create table f5 (a int, t text)",
        "create fulltext index ft on f5 (t)",
        "create table f6 (a int, t text)",
        "alter table f6 add fulltext (t)",
        "create table f7 (a int, t text, key (a), fulltext (t), unique (a))",
        "create table f8 like f7",
        "insert into f8 values (1, 'hello world'), (2, 'other words')",
    ] {
        exec_ok(&mut s, sql);
    }
    for (t, key) in [("f1", "t"), ("f4", "ft"), ("f5", "ft"), ("f6", "t")] {
        let rows = query_rows(&mut s, &format!("show index from {t}"));
        let row: Vec<_> = rows[0]
            .iter()
            .map(|v| v.clone().unwrap_or("NULL".into()))
            .collect();
        assert_eq!(
            (row[2].as_str(), row[5].as_str(), row[10].as_str()),
            (key, "NULL", "FULLTEXT"),
            "{t}"
        );
    }
    assert_eq!(created_order(&mut s, "f8"), "a_2,a,t");
    let ddl = query_rows(&mut s, "show create table f8")[0][1]
        .clone()
        .unwrap();
    assert!(ddl.contains("  FULLTEXT KEY `t` (`t`)\n"), "{ddl}");
    assert_eq!(
        query_scalar(&mut s, "select a from f8 where match (t) against ('hello')"),
        "1"
    );
}
