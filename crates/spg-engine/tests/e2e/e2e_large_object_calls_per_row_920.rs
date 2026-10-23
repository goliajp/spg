//! 9.2.0 — a large-object function called once for each row, with the
//! row's columns as its arguments, as on PostgreSQL 18.6. A call was folded
//! once before the statement ran: with a column for an argument it was "a
//! function that does not exist" (`SELECT lo_unlink(oid) FROM
//! pg_largeobject_metadata` cleans up after an application), and with
//! constants it ran once for all the rows. A call in a filter runs only on
//! the rows its cheaper terms let through, as PostgreSQL tests them first;
//! a function that writes ran on every row, so `DELETE … WHERE
//! lo_unlink(lo) = 1 AND id > 10` would have unlinked every object.

use crate::e2e_before_row_triggers_920::check;

#[test]
fn large_object_calls_run_for_each_row() {
    check(COLUMNS);
    check(STATEMENTS);
    check(RETURNING);
    // a user function the bare name reaches is that function
    check(SHADOWED);
}

#[test]
fn a_call_in_a_filter_runs_after_its_cheaper_terms() {
    check(FILTERS);
}

const COLUMNS: &[(&str, &str)] = &[
    ("create table docs (id int, lo oid)", "CREATE TABLE"),
    (
        "insert into docs values (1, lo_from_bytea(5001, 'one')), (2, lo_from_bytea(5002, 'two')), (3, lo_from_bytea(5003, 'three'))",
        "INSERT 0 3",
    ),
    (
        "select id, lo_get(lo) from docs order by id",
        "1|\\x6f6e65\n2|\\x74776f\n3|\\x7468726565",
    ),
    (
        "select id, length(lo_get(lo, 1, 2)) from docs order by id",
        "1|2\n2|2\n3|2",
    ),
    (
        "select lo_get(oid) from pg_largeobject_metadata order by oid",
        "\\x6f6e65\n\\x74776f\n\\x7468726565",
    ),
    ("select lo_put(lo, 0, 'X') from docs where id = 2", ""),
    ("select lo_get(5002)", "\\x58776f"),
    (
        "select lo_from_bytea(5000 + id + 10, 'copy') from docs order by id",
        "5011\n5012\n5013",
    ),
    ("select count(*) from pg_largeobject_metadata", "6"),
    (
        "select lo_unlink(l.oid) from pg_largeobject_metadata l where l.oid > 5010 order by 1",
        "1\n1\n1",
    ),
    ("select count(*) from pg_largeobject_metadata", "3"),
    (
        "select lo_create(id + 6000) from docs order by 1",
        "6001\n6002\n6003",
    ),
    (
        "select sum(lo_unlink(oid)) from pg_largeobject_metadata",
        "6",
    ),
    ("select count(*) from pg_largeobject_metadata", "0"),
];

const STATEMENTS: &[(&str, &str)] = &[
    ("create table docs (id int, lo oid)", "CREATE TABLE"),
    (
        "insert into docs values (1, lo_from_bytea(5001, 'one')), (2, lo_from_bytea(5002, 'two')), (3, lo_from_bytea(5003, 'three'))",
        "INSERT 0 3",
    ),
    (
        "select id from docs where lo_get(lo) = '\\x74776f' order by id",
        "2",
    ),
    (
        "update docs set lo = lo_from_bytea(0, 'new') where id > 1",
        "UPDATE 2",
    ),
    ("select count(distinct lo), count(*) from docs", "3|3"),
    ("select count(*) from pg_largeobject_metadata", "5"),
    (
        "select id, lo_get(lo) from docs order by id",
        "1|\\x6f6e65\n2|\\x6e6577\n3|\\x6e6577",
    ),
    (
        "insert into docs select id + 10, lo_from_bytea(id + 8000, 'ins') from docs where id < 3",
        "INSERT 0 2",
    ),
    (
        "select id, lo, lo_get(lo) from docs where id > 10 order by id",
        "11|8001|\\x696e73\n12|8002|\\x696e73",
    ),
    (
        "delete from docs where lo_unlink(lo) = 1 and id > 10",
        "DELETE 2",
    ),
    ("select count(*) from docs", "3"),
    ("select count(*) from pg_largeobject_metadata", "5"),
    (
        "select sum(lo_unlink(oid)) from pg_largeobject_metadata",
        "5",
    ),
    ("select count(*) from pg_largeobject_metadata", "0"),
];

const FILTERS: &[(&str, &str)] = &[
    ("create table t (id int)", "CREATE TABLE"),
    ("insert into t values (1), (2), (11), (12)", "INSERT 0 4"),
    ("create table calls (id int)", "CREATE TABLE"),
    (
        "create function logit(n int) returns boolean language plpgsql as $$ begin insert into calls values (n); return true; end $$",
        "CREATE FUNCTION",
    ),
    (
        "select id from t where logit(id) and id > 10 order by id",
        "11\n12",
    ),
    ("select id from calls order by id", "11\n12"),
    ("delete from calls", "DELETE 2"),
    ("delete from t where id > 10 and logit(id)", "DELETE 2"),
    ("select id from calls order by id", "11\n12"),
    ("delete from calls", "DELETE 2"),
    (
        "update t set id = id + 100 where logit(id) and id < 2",
        "UPDATE 1",
    ),
    ("select id from calls order by id", "1"),
    ("select id from t order by id", "2\n101"),
];

const SHADOWED: &[(&str, &str)] = &[
    (
        "create function lo_get(int) returns text language sql as 'select ''mine'''",
        "CREATE FUNCTION",
    ),
    ("select lo_get(42)", "mine"),
    ("create table d (n int)", "CREATE TABLE"),
    ("insert into d values (7), (8)", "INSERT 0 2"),
    ("select lo_get(n) from d order by n", "mine\nmine"),
    ("drop function lo_get(int)", "DROP FUNCTION"),
];

const RETURNING: &[(&str, &str)] = &[
    ("create table docs (id int, lo oid)", "CREATE TABLE"),
    (
        "insert into docs values (1, lo_from_bytea(5001, 'one')), (2, lo_from_bytea(5002, 'two'))",
        "INSERT 0 2",
    ),
    (
        "update docs set id = id + 10 returning id, lo_get(lo)",
        "11|\\x6f6e65\n12|\\x74776f\nUPDATE 2",
    ),
    (
        "delete from docs where id = 12 returning id, lo_unlink(lo)",
        "12|1\nDELETE 1",
    ),
    ("select count(*) from pg_largeobject_metadata", "1"),
    ("select lo_unlink(5001)", "1"),
];
