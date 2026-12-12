//! 9.2.0 — DROP SCHEMA … CASCADE names the operators it drops with the
//! functions behind them, a prefix operator as `(NONE,integer)`; SPG once
//! listed only the two functions. Expected answers are PostgreSQL 18.6's.

use crate::common::ChildGuard;
use crate::e2e_collations_920::notices;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn drop_schema_cascade_names_its_operators() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = ChildGuard(child);
    for sql in [
        "CREATE SCHEMA ab_s",
        "CREATE FUNCTION ab_s.f(int, int) RETURNS bool LANGUAGE sql AS 'select $1 = $2'",
        "CREATE FUNCTION ab_s.g(int) RETURNS int LANGUAGE sql AS 'select -$1'",
        "CREATE OPERATOR ab_s.=== (LEFTARG = int, RIGHTARG = int, FUNCTION = ab_s.f)",
        "CREATE OPERATOR ab_s.@@@ (RIGHTARG = int, FUNCTION = ab_s.g)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        notices(&mut s, "DROP SCHEMA ab_s CASCADE"),
        [(
            String::from("drop cascades to 4 other objects"),
            String::from(
                "drop cascades to function ab_s.f(integer,integer)\n\
                 drop cascades to function ab_s.g(integer)\n\
                 drop cascades to operator ab_s.===(integer,integer)\n\
                 drop cascades to operator ab_s.@@@(NONE,integer)"
            ),
        )]
    );
}
