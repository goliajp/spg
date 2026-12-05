use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, err_of, exec_ok, query_rows, spawn};

#[test]
fn e2e_mysql_ctas_column_definitions_920() {
    let (_guard, address) = spawn();
    let mut s = auth_open_mode_with_db(&address, "il");
    exec_ok(
        &mut s,
        "create table src (id int auto_increment primary key, a int not null default 5, \
         b tinyint(1) not null default 1, e varchar(4) not null comment 'note', v varchar(7))",
    );
    exec_ok(&mut s, "insert into src (e, v) values ('a','b')");
    exec_ok(
        &mut s,
        "create table dst as select src.*, x'4142' bytes, 'xyz' word, concat(v,'zz') joined, \
         1.25 p, null z from src",
    );
    let ddl = query_rows(&mut s, "show create table dst");
    let ddl = ddl[0][1].as_deref().unwrap();
    assert_eq!(
        ddl,
        "CREATE TABLE `dst` (\n  `id` int NOT NULL DEFAULT '0',\n  `a` int NOT NULL DEFAULT '5',\n  \
         `b` tinyint(1) NOT NULL DEFAULT '1',\n  `e` varchar(4) NOT NULL COMMENT 'note',\n  \
         `v` varchar(7) DEFAULT NULL,\n  `bytes` varbinary(2) NOT NULL DEFAULT '',\n  \
         `word` varchar(3) NOT NULL DEFAULT '',\n  `joined` varchar(9) DEFAULT NULL,\n  \
         `p` decimal(3,2) NOT NULL DEFAULT '0.00',\n  `z` varbinary(0) DEFAULT NULL\n) \
         ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci"
    );
    exec_ok(&mut s, "insert into dst (id,e) values (9,'c')");
    assert_eq!(
        query_rows(
            &mut s,
            "select a, b, hex(bytes), word, joined, p from dst order by id"
        ),
        [
            [
                Some("5".into()),
                Some("1".into()),
                Some("4142".into()),
                Some("xyz".into()),
                Some("bzz".into()),
                Some("1.25".into()),
            ],
            [
                Some("5".into()),
                Some("1".into()),
                Some(String::new()),
                Some(String::new()),
                None,
                Some("0.00".into()),
            ],
        ],
    );
    assert_eq!(
        err_of(&mut s, "insert into dst (e,a) values ('d',null)").0,
        1048
    );
    assert_eq!(
        err_of(&mut s, "insert into dst (e,b) values ('d',300)").0,
        1264
    );
}

#[test]
fn mysql_ctas_takes_types_from_all_union_branches() {
    let (_guard, address) = spawn();
    let mut s = auth_open_mode_with_db(&address, "il");
    let cases = [
        (
            "create table tc as select null as n union all select 1",
            "tc",
            "`n` bigint DEFAULT NULL",
            None,
            "1",
        ),
        (
            "create table td as select 1 as n union all select 3000000000",
            "td",
            "`n` bigint NOT NULL DEFAULT '0'",
            Some("1"),
            "3000000000",
        ),
    ];
    for (create, table, definition, first, second) in cases {
        exec_ok(&mut s, create);
        let ddl = query_rows(&mut s, &format!("show create table {table}"));
        let ddl = ddl[0][1].as_deref().unwrap();
        assert!(ddl.contains(definition), "{ddl}");
        let data = query_rows(&mut s, &format!("select n from {table} order by n"));
        assert_eq!(data, [[first.map(str::to_string)], [Some(second.into())]]);
    }
}
