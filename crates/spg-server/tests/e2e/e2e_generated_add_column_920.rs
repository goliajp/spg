//! 9.2.0 — `ALTER TABLE … ADD COLUMN … GENERATED ALWAYS AS (…) STORED`
//! computes the column for the rows already there, as PostgreSQL 18.6's
//! rewrite does: SPG left them NULL (9.1.0 the same). A row deleted out of
//! every snapshot's sight is not computed, by ADD COLUMN or by SET
//! EXPRESSION, so `10 / n` over a deleted `n = 0` does not fail.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn an_added_generated_column_is_computed_for_the_rows_there() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "create function fi(x int) returns int language sql immutable as 'select x * 100'",
        "create table g (n int)",
        "insert into g values (1), (0), (2)",
        "delete from g where n = 0",
        "alter table g add column z int generated always as (10 / n) stored",
        "alter table g add column y int generated always as (fi(n)) stored",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(&mut s, "select * from g order by n"),
        ["1|10|100", "2|5|200"]
    );
    ok(
        &mut s,
        "alter table g alter column z set expression as (20 / n)",
    );
    assert_eq!(
        ok(&mut s, "select * from g order by n"),
        ["1|20|100", "2|10|200"]
    );
    for sql in [
        "insert into g (n) values (5)",
        "update g set n = 4 where n = 5",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(&mut s, "select * from g order by n"),
        ["1|20|100", "2|10|200", "4|5|400"]
    );
    // a live row the expression fails on fails the statement, which adds nothing
    for sql in ["create table h (n int)", "insert into h values (0)"] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err_detail(
            &mut s,
            "alter table h add column z int generated always as (10 / n) stored"
        )
        .0,
        "22012 division by zero"
    );
    assert_eq!(ok(&mut s, "select * from h"), ["0"]);
    child.kill().unwrap();
    child.wait().unwrap();
}
