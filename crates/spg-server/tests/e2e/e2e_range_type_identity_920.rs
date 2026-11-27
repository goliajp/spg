//! 9.2.0 — a value of a range type a user declares is of that type, not
//! of any range over its subtype: two range types over `bigint` do not
//! compare, a column of one takes no other, errors name the type, and a
//! text range orders its bounds by the collation the type declares, here
//! `en_US` in a `C` database. All of it holds after the server is killed,
//! with and without a checkpoint first. The answers are PostgreSQL 18.6's
//! in a `C` database.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::{across_restarts, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const READS: &[(&str, &str)] = &[
    (
        "select r::text, m::text, arr::text, pg_typeof(r)::text, pg_typeof(m)::text, \
         pg_typeof(arr)::text from t",
        "[1,2)|{[1,2),[5,6)}|{\"[3,4)\"}|ri_a|ri_a_multirange|ri_a[]",
    ),
    (
        "select count(*) from t where r = ri_a(1, 2) and m @> r and arr[1] = ri_a(3, 4)",
        "1",
    ),
    (
        "select * from t where r = b",
        "ERROR:  42883: operator does not exist: ri_a = ri_b",
    ),
    (
        "select * from t where arr[1] = b",
        "ERROR:  42883: operator does not exist: ri_a = ri_b",
    ),
    (
        "select string_agg(x::text, ',' order by x) from t2",
        "[a,b),[B,C)",
    ),
    ("select rc6('a', 'B')::text", "[a,B)"),
    (
        "select rc7('a', 'B')::text",
        "ERROR:  22000: range lower bound must be less than or equal to range upper bound",
    ),
    ("select count(*) from t2 where x @> 'A'::text", "1"),
];

#[test]
fn a_user_range_value_keeps_its_type_across_restarts() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "create type ri_a as range (subtype = int8)",
        "create type ri_b as range (subtype = int8)",
        "create type rc6 as range (subtype = text, collation = \"en_US\")",
        "create type rc7 as range (subtype = text)",
        "create table t (r ri_a, m ri_a_multirange, arr ri_a[], b ri_b)",
        "insert into t values (ri_a(1, 2), '{[1,2),[5,6)}', array[ri_a(3, 4)], ri_b(1, 2))",
        "create table t2 (x rc6)",
        "insert into t2 values (rc6('a', 'b')), (rc6('B', 'C'))",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| check(s, READS));
    let mut s = crate::e2e_drop_column_920::reconnect(&dir);
    ok(&mut s, "drop type ri_b cascade");
    ok(&mut s, "create type ri_c as range (subtype = int8)");
    check(
        &mut s,
        &[
            (
                "select ri_a(1, 2) = ri_c(1, 2)",
                "ERROR:  42883: operator does not exist: ri_a = ri_c",
            ),
            (
                "select pg_typeof(ri_c(1, 2))::text, ri_c(1, 2)::text",
                "ri_c|[1,2)",
            ),
        ],
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
