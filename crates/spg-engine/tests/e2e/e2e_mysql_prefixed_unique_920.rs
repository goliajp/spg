//! 9.2.0 — MySQL's table-level `UNIQUE (a(2))`, a prefixed UNIQUE key
//! over several columns, and `ALTER TABLE … ADD UNIQUE (a(2), b)` refuse
//! rows that share the key's prefix, as MySQL 9.7 does. SPG refused the
//! first and third as syntax errors and the second as unsupported. SHOW
//! CREATE TABLE lists every column of a multi-column index (SPG printed
//! the first alone).

use spg_engine::{Engine, QueryResult};

fn my() -> Engine {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    e
}

fn text(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap() {
        QueryResult::Rows { rows, .. } => (rows.iter())
            .map(|r| {
                (r.values.iter())
                    .map(spg_engine::eval::value_to_text)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect::<Vec<_>>()
            .join(", "),
        other => panic!("{other:?}"),
    }
}

fn refused(e: &mut Engine, sql: &str, entry: &str) {
    let err = e.execute(sql).unwrap_err().to_string();
    assert!(
        err.contains(&format!("Duplicate entry '{entry}'")),
        "{sql}: {err}"
    );
}

#[test]
fn a_prefixed_unique_key_refuses_a_shared_prefix() {
    let mut e = my();
    for sql in [
        "create table k1 (a varchar(10), b int, unique (a(2)))",
        "create table k3 (a varchar(10), b int, unique key uk3 (a(2), b))",
        "create table k5 (a varchar(10), b int)",
        "alter table k5 add unique (a(2), b)",
        "create table k6 (a varchar(10), b int, constraint c6 unique (b, a(3)))",
        "insert into k1 values ('abX', 1)",
        "insert into k3 values ('abX', 1), ('abY', 2)",
        "insert into k5 values ('abX', 1)",
        "insert into k6 values ('abcX', 1)",
    ] {
        e.execute(sql).unwrap();
    }
    refused(&mut e, "insert into k1 values ('abY', 2)", "ab");
    refused(&mut e, "insert into k3 values ('abZ', 1)", "ab-1");
    refused(&mut e, "insert into k5 values ('abY', 1)", "ab-1");
    refused(&mut e, "insert into k6 values ('abcY', 1)", "1-abc");
    e.execute("insert into k6 values ('abcZ', 1) on duplicate key update b = 9")
        .unwrap();
    assert_eq!(text(&mut e, "select a, b from k6"), "abcX 9");
    let ddl = text(&mut e, "show create table k1");
    assert!(ddl.contains("UNIQUE KEY `a` (`a`(2))"), "{ddl}");
    assert_eq!(
        text(
            &mut e,
            "select index_name, seq_in_index, column_name, non_unique \
             from information_schema.statistics where table_name = 'k5' order by 2"
        ),
        "a 1 a 0, a 2 b 0"
    );
}

#[test]
fn show_create_table_lists_every_key_column() {
    let mut e = my();
    for sql in [
        "create table m1 (a varchar(10), b int)",
        "create unique index u1 on m1 (a, b)",
        "create index i3 on m1 (b, a)",
    ] {
        e.execute(sql).unwrap();
    }
    let ddl = text(&mut e, "show create table m1");
    assert!(ddl.contains("UNIQUE KEY `u1` (`a`,`b`)"), "{ddl}");
    assert!(ddl.contains("KEY `i3` (`b`,`a`)"), "{ddl}");
}

/// Expectations are MySQL 9.7.2's: a prefix is compared by its column's
/// collation, as a whole column is.
#[test]
fn a_prefix_is_compared_by_its_columns_collation() {
    let mut e = my();
    for sql in [
        "create table c1 (id int, s text, unique (s(20)))",
        "create table c2 (id int, s varchar(40) collate utf8mb4_bin, unique (s(20)))",
        "create table c3 (a text, b text collate \"utf8mb4_0900_ai_ci\", unique (a(20), b(20)))",
        "create table c4 (n int, s text, unique (n, s(3)))",
        "create table c5 (s varchar(40), primary key (s(3)))",
        "create table c6 (id int, s varchar(40))",
        "insert into c1 values (1, 'Foo'), (2, 'Bar')",
        "insert into c2 values (1, 'Foo'), (2, 'FOO')",
        "insert into c3 values ('x', 'Foo')",
        "insert into c3 values ('y', 'FOO')",
        "insert into c4 values (1, 'abcX'), (2, 'ABCY')",
        "insert into c5 values ('abcX')",
        "insert into c6 values (1, 'Foo'), (2, 'FOO')",
    ] {
        e.execute(sql).unwrap();
    }
    for (sql, entry) in [
        ("insert into c1 values (3, 'FOO')", "FOO"),
        ("insert into c1 values (3, 'q'), (4, 'Q')", "Q"),
        ("update c1 set s = 'bAR' where id = 1", "bAR"),
        ("insert into c3 values ('X', 'fOO')", "X-fOO"),
        ("insert into c4 values (1, 'ABCZ')", "1-ABC"),
        ("insert into c5 values ('ABCZ')", "ABC"),
        ("insert into c1 values (3, 'föö')", "föö"),
    ] {
        refused(&mut e, sql, entry);
    }
    let err = e
        .execute("create unique index u6 on c6 (s(2))")
        .unwrap_err()
        .to_string();
    assert!(err.contains("for key 'c6.u6'"), "{err}");
    e.execute("insert into c1 values (9, 'fOO') on duplicate key update id = 7")
        .unwrap();
    assert_eq!(
        text(&mut e, "select id, s from c1 order by id"),
        "2 Bar, 7 Foo"
    );
    // a PostgreSQL session on the same tables
    e.set_mysql_dialect(false);
    for sql in [
        "insert into c1 values (3, 'foo')",
        "insert into c3 values ('X', 'foo')",
        "insert into c4 values (1, 'ABCZ')",
    ] {
        let err = e.execute(sql).unwrap_err().to_string();
        assert!(err.contains("duplicate key value"), "{sql}: {err}");
    }
}

/// ON CONFLICT, which only a PostgreSQL session writes, meets the row the
/// key's collation takes for the same, as the insert check beside it does.
#[test]
fn on_conflict_meets_a_row_of_the_same_folded_prefix() {
    let mut e = my();
    for sql in [
        "create table c1 (id int, s text, unique (s(20)))",
        "create table c3 (id int, a text, b text, unique (a(20), b(20)))",
        "create table c8 (id int, a varchar(20), b text, unique (a, b(3)))",
        "create table c9 (id int, n int, b text, unique (n, b(3)))",
        "insert into c1 values (1, 'Foo')",
        "insert into c3 values (1, 'Foo', 'Bar')",
        "insert into c8 values (1, 'Foo', 'Barx')",
        "insert into c9 values (1, 1, 'Barx')",
    ] {
        e.execute(sql).unwrap();
    }
    e.set_mysql_dialect(false);
    for (table, rows, target) in [
        ("c1", ["'Foo'", "'FOO'"], "(left(s, 20))"),
        (
            "c3",
            ["'Foo', 'Bar'", "'FOO', 'bar'"],
            "(left(a, 20)), (left(b, 20))",
        ),
        ("c8", ["'Foo', 'Bary'", "'FOO', 'BARY'"], "a, (left(b, 3))"),
        ("c9", ["1, 'Bary'", "1, 'BARY'"], "n, (left(b, 3))"),
    ] {
        let held = text(&mut e, &format!("select * from {table}"));
        for (at, row) in rows.iter().enumerate() {
            let insert = format!("insert into {table} values ({}, {row}) on conflict", at + 5);
            e.execute(&format!("{insert} do nothing")).unwrap();
            assert_eq!(text(&mut e, &format!("select * from {table}")), held);
            let update = format!("{insert} ({target}) do update set id = excluded.id");
            e.execute(&update).unwrap();
            let now = text(&mut e, &format!("select id from {table}"));
            assert_eq!(now, (at + 5).to_string(), "{update}");
            e.execute(&format!("update {table} set id = 1")).unwrap();
        }
    }
}
