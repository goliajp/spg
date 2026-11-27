//! 9.2.0 — what a client is told of an `unnest` of rows and of a cast to
//! `record[]` before the statement runs: a select list's unnest of
//! anonymous records is `record` (2249), of a row type's array that type;
//! in FROM it is the row type's fields, or a column definition list's
//! columns. SPG told text. A column definition list on an array that is
//! not of records is refused before any row, as an autocommit SELECT over
//! the wire runs it too. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, start};
use crate::e2e_range_arrays_920::described_oids;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn unnest_of_rows_is_described_before_the_statement_runs() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "create type g3 as (a int, b text)");
    let oid = |s: &mut std::net::TcpStream, col: &str| -> u32 {
        let sql = format!("select {col} from pg_type where typname = 'g3'");
        ok(s, &sql)[0].parse().unwrap()
    };
    let (row, rows) = (oid(&mut s, "oid"), oid(&mut s, "typarray"));
    for (sql, want) in [
        ("select unnest(array[row(1, 2)])", &[2249][..]),
        ("select array[]::record[]", &[2287]),
        ("select '{}'::record[]", &[2287]),
        ("select unnest(array[row(1, 'a')::g3])", &[row]),
        ("select array(select row(1, 'a')::g3)", &[rows]),
        ("select array_agg(row(1, 'a')::g3)", &[rows]),
        (
            "select u.* from unnest(array(select row(1, 'a')::g3)) u",
            &[23, 25],
        ),
        (
            "select * from unnest(array[row(1, 'x'::text)]) as u(a int, b text)",
            &[23, 25],
        ),
    ] {
        assert_eq!(described_oids(&mut s, sql), want, "{sql}");
    }
    for sql in [
        "select * from unnest(array[1, 2]) as u(a int)",
        "select a from unnest(array[1, 2]) as u(a int)",
    ] {
        assert!(
            err(&mut s, sql).contains(
                "a column definition list is only allowed for functions returning \"record\""
            ),
            "{sql}"
        );
    }
}
