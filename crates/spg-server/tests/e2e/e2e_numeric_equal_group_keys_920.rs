//! 9.2.0 — grouping and `count(distinct …)` keyed a record and a numeric
//! array by their written form, so `(1.0,a)` and `(1.00,a)`, or `{1.0}`
//! and `{1.00}`, made two groups where PostgreSQL 18.6's numeric `=` makes
//! one: `count(distinct r)` over (1.0,a), (1.00,a), (2,b) answered 3, not
//! 2. A group shows the first value it met. Expected values are
//! PostgreSQL 18.6's.

use crate::common;
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

const SETUP: [&str; 7] = [
    "create type cnum as (n numeric, t text)",
    "create table d(id int, r cnum, a numeric[])",
    "insert into d values (1, row(1.0,'a'), '{1.0}'), (2, row(1.00,'a'), '{1.00}'), \
     (3, row(2,'b'), '{2}'), (4, null, null), (5, row(null,'a'), '{null}'), \
     (6, row(null,'a'), '{null}')",
    "create table ra(id int, r cnum[])",
    "insert into ra values (1, array[row(1.0,'a')::cnum]), (2, array[row(1.00,'a')::cnum]), \
     (3, array[row(2,'b')::cnum])",
    "create table ua(a numeric[] unique)",
    "insert into ua values ('{1.0}')",
];

const CASES: [(&str, &str); 19] = [
    ("select count(distinct r) from d where id <= 3", "2"),
    ("select count(distinct r), count(distinct a) from d", "3|3"),
    (
        "select r, count(*) from d group by r order by 1",
        "(1.0,a)|2,(2,b)|1,(,a)|2,NULL|1",
    ),
    (
        "select a, count(*) from d group by a order by 1",
        "{1.0}|2,{2}|1,{NULL}|2,NULL|1",
    ),
    (
        "select r, a from d group by r, a order by 1, 2",
        "(1.0,a)|{1.0},(2,b)|{2},(,a)|{NULL},NULL|NULL",
    ),
    ("select count(*) from (select distinct r, a from d) s", "4"),
    ("select count(distinct (id % 1, r)) from d", "4"),
    (
        "select count(distinct row((r).n, (r).t)) from d where id <= 3",
        "2",
    ),
    (
        "select array_agg(distinct r) from d where id <= 3",
        "{\"(1.0,a)\",\"(2,b)\"}",
    ),
    ("select count(distinct r) from ra", "2"),
    ("select count(*) from (select r from ra group by r) s", "2"),
    ("select count(*) from (select distinct r from ra) s", "2"),
    ("select count(*) from d x join d y on x.a = y.a", "9"),
    (
        "select count(*) from d x join (select distinct a from d) y on x.a = y.a",
        "5",
    ),
    (
        "select count(*) from d x join (select distinct r from d) y on x.r = y.r",
        "5",
    ),
    (
        "select count(distinct v) from (values (row(1.0,'a')::cnum), (row(1.00,'a')::cnum)) t(v)",
        "1",
    ),
    (
        "select count(distinct v) from (values (row(row(1.0,'a')::cnum, 1)), \
         (row(row(1.00,'a')::cnum, 1))) t(v)",
        "1",
    ),
    (
        "select count(distinct v) from (values (array[1.0,2]), (array[1.00,2.0]), \
         (array[1,2,3])) t(v)",
        "2",
    ),
    (
        "select count(*) from (select r from d union select r from d) s",
        "4",
    ),
];

#[test]
fn numerically_equal_records_and_arrays_share_a_group() {
    let dir = unique_dir();
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .spawn();
    let _guard = common::ChildGuard(child);
    let mut s = connect(&addrs.pgwire.expect("pgwire"));
    for sql in SETUP {
        ok(&mut s, sql);
    }
    for (sql, want) in CASES {
        assert_eq!(ok(&mut s, sql).join(","), want, "{sql}");
    }
    let dup = crate::e2e_table_locks_920::err_detail(&mut s, "insert into ua values ('{1.00}')");
    assert_eq!(
        dup.0,
        "23505 duplicate key value violates unique constraint \"ua_a_key\""
    );
}

/// An array of more than one dimension keyed by its debug form too:
/// `{{1.0,2},{3,4}}` and `{{1.00,2},{3,4}}` made two groups, joined on
/// nothing and both went into a UNIQUE column. Its bounds stay part of the
/// value: `{1,2,3,4}`, `{{1,2},{3,4}}` and `[0:1][1:2]={{1,2},{3,4}}` differ.
#[test]
fn numerically_equal_multidimensional_arrays_share_a_group() {
    let dir = unique_dir();
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .spawn();
    let _guard = common::ChildGuard(child);
    let mut s = connect(&addrs.pgwire.expect("pgwire"));
    ok(&mut s, "create table m(id int, a numeric[])");
    ok(
        &mut s,
        "insert into m values (1,'{{1.0,2},{3,4}}'), (2,'{{1.00,2},{3,4}}'), (3,'{1,2,3,4}'), \
         (4,'{{1,2},{3,4}}'), (5,'{{1,2,3,4}}'), (6,'{{{1,2},{3,4}}}'), \
         (7,'[0:1][1:2]={{1,2},{3,4}}'), (8,null)",
    );
    for (sql, want) in [
        (
            "select a, count(*) from m group by a order by min(id)",
            "{{1.0,2},{3,4}}|3,{1,2,3,4}|1,{{1,2,3,4}}|1,{{{1,2},{3,4}}}|1,\
             [0:1][1:2]={{1,2},{3,4}}|1,NULL|1",
        ),
        ("select count(distinct a) from m", "5"),
        ("select count(*) from (select distinct a from m) s", "6"),
        (
            "select count(*) from (select a from m union select a from m) s",
            "6",
        ),
        (
            "select x.id || '-' || y.id from m x join m y on x.a = y.a \
             where x.id < y.id order by x.id, y.id",
            "1-2,1-4,2-4",
        ),
        (
            "select x.id || '-' || y.id from m x join (select distinct a from m) z \
             on x.a = z.a join m y on y.a = z.a where x.id < y.id order by x.id, y.id",
            "1-2,1-4,2-4",
        ),
        (
            "select count(distinct v) from (values ('{{1.0,2},{3,4}}'::numeric[]), \
             ('{{1.00,2.0},{3,4}}'::numeric[]), ('{1,2,3,4}'::numeric[])) t(v)",
            "2",
        ),
        (
            "select count(distinct v) from (values (array[[1.0,2],[3,4]]), \
             (array[[1.00,2],[3,4]]), (array[1,2,3,4]::numeric[])) t(v)",
            "2",
        ),
    ] {
        assert_eq!(ok(&mut s, sql).join(","), want, "{sql}");
    }
    ok(&mut s, "create table mu(a numeric[] unique)");
    ok(&mut s, "insert into mu values ('{{1.0,2},{3,4}}')");
    let dup = crate::e2e_table_locks_920::err_detail(
        &mut s,
        "insert into mu values ('{{1.00,2},{3,4}}')",
    );
    assert_eq!(
        dup.0,
        "23505 duplicate key value violates unique constraint \"mu_a_key\""
    );
    ok(&mut s, "insert into mu values ('{1,2,3,4}')");
    ok(&mut s, "insert into mu values ('{{1,2,3,4}}')");
    assert_eq!(
        ok(&mut s, "select a from mu order by 1").join(","),
        "{1,2,3,4},{{1,2,3,4}},{{1.0,2},{3,4}}"
    );
}
