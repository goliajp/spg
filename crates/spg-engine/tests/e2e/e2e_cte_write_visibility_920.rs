//! In a transaction that keeps its own copy of the database (an embedded
//! engine's), what a data-modifying WITH query writes, the rest of its
//! statement does not see, while the transaction's earlier statements' writes
//! show, as on PostgreSQL 18.6. SPG counted the WITH query's rows, and
//! `with c as (insert … 9) update x … where k = 9` updated the row just
//! inserted. Expected values are PostgreSQL 18.6's.

use spg_engine::{Engine, QueryResult};

/// The one value `sql` answers, or its affected-row count.
fn answer(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x}")) {
        QueryResult::Rows { rows, .. } => format!("{:?}", rows[0].values[0]),
        QueryResult::CommandOk { affected, .. } => format!("ok {affected}"),
        _ => String::from("other"),
    }
}

#[test]
fn a_transactions_statement_reads_as_of_its_start() {
    let mut e = Engine::new();
    for (sql, want) in [
        ("create table x (k int)", "ok 0"),
        ("insert into x values (1), (2)", "ok 2"),
        ("begin", "ok 0"),
        ("insert into x values (3)", "ok 1"),
        (
            "with c as (insert into x values (7) returning k) select count(*) from x",
            "BigInt(3)",
        ),
        (
            "with c as (insert into x values (9) returning k) \
             update x set k = k * 100 where k = 9",
            "ok 0",
        ),
        ("savepoint a", "ok 0"),
        (
            "with c as (delete from x where k = 1 returning k) select count(*) from x",
            "BigInt(5)",
        ),
        ("select count(*) from x", "BigInt(4)"),
        ("rollback to a", "ok 0"),
        ("select count(*) from x", "BigInt(5)"),
        ("commit", "ok 0"),
        ("begin", "ok 0"),
        (
            "with c as (insert into x values (10) returning k) select count(*) from x",
            "BigInt(5)",
        ),
        ("rollback", "ok 0"),
        (
            "select string_agg(k::text, ',' order by k) from x",
            "Text(\"1,2,3,7,9\")",
        ),
    ] {
        assert_eq!(answer(&mut e, sql), want, "{sql}");
    }
}

/// With the in-place write path off, a DELETE removes rows outright, and
/// the rest of the statement still has to see what its WITH query deleted.
#[test]
fn and_with_the_in_place_path_off() {
    let mut e = Engine::new();
    e.set_mvcc_inplace(false);
    for (sql, want) in [
        ("create table x (k int)", "ok 0"),
        ("insert into x values (1), (2), (3)", "ok 3"),
        (
            "with c as (delete from x where k = 2 returning k) select count(*) from x",
            "BigInt(3)",
        ),
        ("select count(*) from x", "BigInt(2)"),
        (
            "with c as (update x set k = k + 10 where k = 3 returning k) \
             select string_agg(k::text, ',' order by k) from x",
            "Text(\"1,3\")",
        ),
        ("begin", "ok 0"),
        (
            "with c as (delete from x where k = 1 returning k) select count(*) from x",
            "BigInt(2)",
        ),
        ("select count(*) from x", "BigInt(1)"),
        ("rollback", "ok 0"),
        (
            "select string_agg(k::text, ',' order by k) from x",
            "Text(\"1,13\")",
        ),
    ] {
        assert_eq!(answer(&mut e, sql), want, "{sql}");
    }
}
