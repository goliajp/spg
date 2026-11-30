//! 9.2.0 — what MySQL 9.7.2 reports about keys, reported alike: a
//! duplicate INSERT or UPDATE quotes the new row's value as written
//! (`Duplicate entry 'X'` where 'x' is stored), SHOW CREATE TABLE prints
//! the PRIMARY KEY first, SHOW INDEX counts each prefix's distinct values
//! as its Cardinality, and ANALYZE TABLE names the table with its
//! database. SPG quoted the folded key, printed the PRIMARY KEY after
//! the UNIQUE KEYs, reported Cardinality 0, and named the table alone.
//!
//! A PRIMARY KEY over a column prefix, `PRIMARY KEY (a(4))`, keys the
//! prefix and reads back as written (a prefix as long as its column is the
//! column); SPG refused it as a syntax error. A NULL into a NOT NULL column
//! is `Column 'a' cannot be null`, and NOT NULL over a column holding one
//! 1138 `Invalid use of NULL value`, where SPG spoke PostgreSQL's words.
//!
//! `ALTER TABLE t DROP PRIMARY KEY` drops the key and its index, keeps the
//! columns NOT NULL, refuses (1075) when an AUTO_INCREMENT column has no
//! other key, and is 1091 on a table with none; SPG refused it as a syntax
//! error. `DROP INDEX` drops a UNIQUE key by the name SHOW CREATE TABLE
//! gives it, and `PRIMARY` the primary key, where SPG answered 1091.

use crate::e2e_mysqlwire_query::{auth_open_mode, err_of, exec_ok, query_rows, spawn};

#[test]
fn mysql_reports_keys_as_mysql_does() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    for sql in [
        "create table a (id int, s varchar(10), n int, unique (s))",
        "insert into a values (1, 'x', 1)",
        "create unique index an on a (n, s)",
        "insert into a values (5, 'q', 1)",
        "create table b (id int primary key, s varchar(10))",
        "create unique index bs on b (s)",
        "insert into b values (1, 'Abc'), (3, 'q')",
    ] {
        exec_ok(&mut s, sql);
    }
    for (sql, entry, key) in [
        ("insert into a values (2, 'X', 1)", "X", "a.s"),
        ("insert into a values (3, 'y', 1), (4, 'Y', 1)", "Y", "a.s"),
        ("update a set s = 'Q' where id = 1", "Q", "a.s"),
        ("insert into b values (2, 'aBC')", "aBC", "b.bs"),
        ("update b set s = 'ABC' where id = 3", "ABC", "b.bs"),
    ] {
        assert_eq!(
            err_of(&mut s, sql),
            (
                1062,
                "23000".into(),
                format!("Duplicate entry '{entry}' for key '{key}'")
            ),
            "{sql}"
        );
    }
    exec_ok(
        &mut s,
        "create table t1 (Abc int, Def varchar(10), g int, unique (Def), primary key (Abc))",
    );
    exec_ok(&mut s, "insert into t1 values (1, 'x', 1), (2, 'y', 1)");
    let ddl = query_rows(&mut s, "show create table t1")[0][1]
        .clone()
        .unwrap();
    assert!(ddl.find("PRIMARY KEY") < ddl.find("UNIQUE KEY"), "{ddl}");
    let cardinality: Vec<String> = query_rows(&mut s, "show index from t1")
        .into_iter()
        .map(|r| format!("{}:{}", r[2].clone().unwrap(), r[6].clone().unwrap()))
        .collect();
    assert_eq!(cardinality, ["PRIMARY:2", "Def:2"]);
    assert_eq!(
        query_rows(&mut s, "analyze table t1")[0][0].as_deref(),
        Some("spg.t1")
    );
}

#[test]
fn a_prefixed_primary_key_keys_its_prefix() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    for sql in [
        "create table p (a varchar(10), b int, primary key (a(4)))",
        "insert into p values ('abcdef', 1)",
        "create table w (a varchar(4), primary key (a(4)))",
        "create table q (a varchar(10), b int)",
        "alter table q add primary key (a(3), b)",
        "create table n (a varchar(5))",
        "insert into n values (null)",
    ] {
        exec_ok(&mut s, sql);
    }
    let duplicate = (
        1062,
        "23000".into(),
        "Duplicate entry 'abcd' for key 'p.PRIMARY'".into(),
    );
    assert_eq!(
        err_of(&mut s, "insert into p values ('abcdzz', 2)"),
        duplicate
    );
    let ddl = |s: &mut _, t: &str| {
        query_rows(s, &format!("show create table {t}"))[0][1]
            .clone()
            .unwrap()
    };
    assert!(ddl(&mut s, "p").contains("`a` varchar(10) NOT NULL"));
    assert!(ddl(&mut s, "p").ends_with(
        "PRIMARY KEY (`a`(4))\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci"
    ));
    assert!(ddl(&mut s, "w").contains("PRIMARY KEY (`a`)\n"));
    assert!(ddl(&mut s, "q").contains("PRIMARY KEY (`a`(3),`b`)\n"));
    let keys = query_rows(
        &mut s,
        "select column_key from information_schema.columns where table_name = 'p' order by ordinal_position",
    );
    assert_eq!(keys, [[Some("PRI".to_string())], [Some(String::new())]]);
    // the prefixed key, and one whose prefix is its whole column, are primary keys
    let sql = "select table_name, constraint_type from information_schema.table_constraints \
               where table_name in ('p', 'w') order by 1";
    let kinds: Vec<String> = (query_rows(&mut s, sql).into_iter())
        .map(|r| format!("{}:{}", r[0].clone().unwrap(), r[1].clone().unwrap()))
        .collect();
    assert_eq!(kinds, ["p:PRIMARY KEY", "w:PRIMARY KEY"]);
    // a prefix as long as its column is a plain primary key, which PG's catalog lists
    exec_ok(&mut s, "create table x (a varchar(4), b int)");
    exec_ok(&mut s, "alter table x add primary key (a(4), b)");
    let sql = "select r.relname from pg_catalog.pg_constraint c join pg_catalog.pg_class r \
               on r.oid = c.conrelid where c.contype = 'p' and r.relname in ('p', 'w', 'x') order by 1";
    assert_eq!(
        query_rows(&mut s, sql),
        [[Some("w".to_string())], [Some("x".to_string())]]
    );
    let null = (1048, "23000".into(), "Column 'a' cannot be null".into());
    assert_eq!(err_of(&mut s, "insert into p values (null, 3)"), null);
    let invalid = (1138, "22004".into(), "Invalid use of NULL value".into());
    assert_eq!(
        err_of(&mut s, "alter table n add primary key (a(2))"),
        invalid
    );
}

#[test]
fn drop_primary_key_drops_it_as_mysql_does() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    for sql in [
        "create table a (id int primary key, v int)",
        "insert into a values (1, 1)",
        "alter table a drop primary key",
        "insert into a values (1, 2)",
        "create table p (a varchar(10), primary key (a(4)))",
        "alter table p drop primary key",
        "create table c (a int, b int, primary key (a, b))",
        "alter table c drop primary key, add primary key (b)",
        "create table s (id int not null auto_increment primary key)",
        // another key on the AUTO_INCREMENT column lets the primary one go
        "create table s2 (id int not null auto_increment, primary key (id), key (id))",
        "alter table s2 drop primary key",
        "create table n (x int)",
    ] {
        exec_ok(&mut s, sql);
    }
    let ddl = |s: &mut _, t: &str| {
        query_rows(s, &format!("show create table {t}"))[0][1]
            .clone()
            .unwrap()
    };
    let tail = "\n) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci";
    assert_eq!(
        ddl(&mut s, "a"),
        format!("CREATE TABLE `a` (\n  `id` int NOT NULL,\n  `v` int DEFAULT NULL{tail}")
    );
    assert_eq!(
        ddl(&mut s, "p"),
        format!("CREATE TABLE `p` (\n  `a` varchar(10) NOT NULL{tail}")
    );
    assert!(ddl(&mut s, "c").ends_with(&format!("NOT NULL,\n  PRIMARY KEY (`b`){tail}")));
    let auto = "Incorrect table definition; there can be only one auto column and it must be defined as a key";
    assert_eq!(
        err_of(&mut s, "alter table s drop primary key"),
        (1075, "42000".into(), auto.into())
    );
    let none = "Can't DROP 'PRIMARY'; check that column/key exists";
    assert_eq!(
        err_of(&mut s, "alter table n drop primary key"),
        (1091, "42000".into(), none.into())
    );
}

#[test]
fn drop_index_drops_a_key_by_its_name() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    for sql in [
        "create table u (a int, unique (a), b int unique, c int, constraint cc unique (c))",
        "alter table u drop index a",
        "alter table u drop key b",
        "drop index cc on u",
        "insert into u values (1, 1, 1), (1, 1, 1)",
        "create table k (a int primary key)",
        "alter table k drop index `PRIMARY`",
        "insert into k values (1), (1)",
        "create table s (id int auto_increment primary key)",
    ] {
        exec_ok(&mut s, sql);
    }
    let ddl = |s: &mut _, t: &str| {
        query_rows(s, &format!("show create table {t}"))[0][1]
            .clone()
            .unwrap()
    };
    assert!(!ddl(&mut s, "u").contains("KEY"), "{}", ddl(&mut s, "u"));
    assert!(!ddl(&mut s, "k").contains("KEY"), "{}", ddl(&mut s, "k"));
    let auto = "Incorrect table definition; there can be only one auto column and it must be defined as a key";
    assert_eq!(
        err_of(&mut s, "alter table s drop index `PRIMARY`"),
        (1075, "42000".into(), auto.into())
    );
}
