//! 9.2.0 — on an `en_US.utf8` database a record compares field by field,
//! each text field under the collation its type declares or else the
//! database's, and a NULL field after any value: in a comparison, a sort,
//! DISTINCT, GROUP BY, an aggregate's ORDER BY and a window alike. A stored
//! record compared as its bytes, so `(1,B)` sorted before `(1,a)`.
//! Expected values are PostgreSQL 18.6's for the same statements.

use crate::common;
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

#[test]
fn records_compare_under_the_database_collation() {
    let dir = unique_dir();
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .env("SPG_LC_COLLATE", "en_US.utf8")
        .spawn();
    let _guard = common::ChildGuard(child);
    let mut s = connect(&addrs.pgwire.expect("pgwire"));
    for sql in [
        "create type cp as (x int, y text)",
        "create type cpc as (y text collate \"C\", x int)",
        "create type nest as (a cpc, b text)",
        "create table t(id int, r cp)",
        "insert into t values (1,row(1,'a')),(2,row(1,'B')),(3,row(1,'b')),(4,row(1,'A')), \
         (5,row(1,null)),(6,row(null,'a')),(7,null),(8,row(10,'a')),(9,row(2,'a'))",
        "create table rr(a int, b text)",
        "insert into rr values (1,'a'),(1,'B'),(1,'b'),(1,'A')",
        "create table tc(r cpc)",
        "insert into tc values (row('a',1)),(row('B',1)),(row('b',1)),(row('A',1))",
        "create table tn(n nest)",
        "insert into tn values (row(row('a',1),'x')),(row(row('B',1),'x')), \
         (row(row('b',1),'y')),(row(row('A',1),'Y'))",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "select string_agg(id::text, ',' order by r, id) from t",
            "1,4,3,2,5,9,8,6,7",
        ),
        (
            "select string_agg(id::text, ',' order by id) from t where r < row(1,'B')::cp",
            "1,3,4",
        ),
        (
            "select string_agg(id::text, ',' order by id) from t \
             where r between row(1,'A')::cp and row(1,'b')::cp",
            "3,4",
        ),
        (
            "select row(1,null)::cp < row(1,'a')::cp, row(1,'a')::cp < row(1,'B')::cp, \
             row(1,'a') < row(1,'B')",
            "f|t|t",
        ),
        (
            "select string_agg(r::text, ' ') from (select r from t order by r desc) s",
            "(,a) (10,a) (2,a) (1,) (1,B) (1,b) (1,A) (1,a)",
        ),
        (
            "select string_agg(r::text, ' ') from (select distinct r from t \
             where id <> 7 order by r) s",
            "(1,a) (1,A) (1,b) (1,B) (1,) (2,a) (10,a) (,a)",
        ),
        (
            "select string_agg(r::text || '=' || c, ' ') from (select r, count(*) c from t \
             where id < 5 group by r order by r) s",
            "(1,a)=1 (1,A)=1 (1,b)=1 (1,B)=1",
        ),
        (
            "select array_agg(r order by r) from t where id < 5",
            "{\"(1,a)\",\"(1,A)\",\"(1,b)\",\"(1,B)\"}",
        ),
        (
            "select string_agg(id::text, ',' order by r desc, id) from t",
            "7,6,8,9,5,2,3,4,1",
        ),
        (
            "select string_agg(id || ':' || rk, ',' order by id) from \
             (select id, rank() over (order by r) rk from t where id < 5) s",
            "1:1,2:4,3:3,4:2",
        ),
        (
            "select greatest(row(1,'a')::cp, row(1,'B')::cp), least(row(1,'a')::cp, row(1,'B')::cp)",
            "(1,B)|(1,a)",
        ),
        (
            "select string_agg(r::text, ' ' order by r) from rr r",
            "(1,a) (1,A) (1,b) (1,B)",
        ),
        (
            "select string_agg(r::text, ' ') from (select r from tc order by r) s",
            "(A,1) (B,1) (a,1) (b,1)",
        ),
        (
            "select string_agg(r::text, ' ' order by r) from tc where r < row('a',1)::cpc",
            "(A,1) (B,1)",
        ),
        (
            "select string_agg(n::text, ' ') from (select n from tn order by n) s",
            "(\"(A,1)\",Y) (\"(B,1)\",x) (\"(a,1)\",x) (\"(b,1)\",y)",
        ),
    ] {
        assert_eq!(ok(&mut s, sql).join(","), want, "{sql}");
    }
}
