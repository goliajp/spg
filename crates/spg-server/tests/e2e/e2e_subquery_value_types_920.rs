//! 9.2.0 — a scalar subquery's value keeps the type its column declares
//! where the value alone cannot say it: an oid is no bigint and a name no
//! text of unknown type. `pg_typeof((select o from d))` answered `bigint`
//! where PostgreSQL 18.6 answers `oid` (9.1.0 the same), and so did a
//! subquery over `lo_create`; a name came back `unknown`.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn a_scalar_subquery_keeps_its_column_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "create table d (o oid, r regclass, x xid, n name, c \"char\", i int2, b bit(3))",
        "insert into d values (5, 'd', '7', 'nm', 'c', 3, b'101')",
    ] {
        ok(&mut s, sql);
    }
    for (inner, want) in [
        ("select 1::oid", "oid"),
        ("select o from d", "oid"),
        ("select o from d where false", "oid"),
        ("select r from d", "regclass"),
        ("select x from d", "xid"),
        ("select n from d", "name"),
        ("select c from d", "\"char\""),
        ("select i from d", "smallint"),
        ("select b from d", "bit"),
        ("select lo_create(7003)", "oid"),
    ] {
        assert_eq!(
            ok(&mut s, &format!("select pg_typeof(({inner}))")),
            [want],
            "{inner}"
        );
    }
    assert_eq!(ok(&mut s, "select (select o from d) = 5"), ["t"]);
    assert_eq!(ok(&mut s, "select (select r from d)"), ["d"]);
    assert_eq!(
        err_detail(&mut s, "select (select o from d) + 1").0,
        "42883 operator does not exist: oid + integer"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
