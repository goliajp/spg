//! 9.2.0 — what a client is told of records before a statement runs: an
//! array of a relation's rows is its row type's array, `ARRAY(subquery)`
//! of records `record[]` (2287) and named `array`. SPG told text. Expected
//! values are PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_from_item_describe_wire_v7410::describe_and_run;
use crate::e2e_range_arrays_920::described_oids;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn records_are_described_before_the_statement_runs() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create table rr (a int, b text)", ""),
            ("insert into rr values (1, 'x')", ""),
            (
                "select pg_typeof(null::record), pg_typeof(array[rr]) from rr",
                "record|rr[]",
            ),
        ],
    );
    let oid = |s: &mut std::net::TcpStream, col: &str| -> u32 {
        let sql = format!("select {col} from pg_type where typname = 'rr'");
        ok(s, &sql)[0].parse().unwrap()
    };
    let (row, rows) = (oid(&mut s, "oid"), oid(&mut s, "typarray"));
    for (sql, want) in [
        ("select array[rr] from rr", rows),
        ("select array_agg(rr) from rr", rows),
        ("select array_agg(rr order by a) from rr", rows),
        ("select array(select rr from rr)", rows),
        ("select x from (select array_agg(rr) x from rr) s", rows),
        ("select (array_agg(rr))[1] from rr", row),
        ("select array(select row(1, 2))", 2287),
    ] {
        assert_eq!(described_oids(&mut s, sql), [want], "{sql}");
    }
    for sql in ["select array(select 1)", "select array(select row(1, 2))"] {
        assert_eq!(
            describe_and_run(&mut s, sql, &[]).columns,
            ["array"],
            "{sql}"
        );
    }
}
