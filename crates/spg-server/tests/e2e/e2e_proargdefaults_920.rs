//! 9.2.0 — `pg_proc.proargdefaults` holds a routine's argument defaults, as
//! on PostgreSQL 18.6, so `pg_get_expr(proargdefaults, 0)` reads them back
//! (`5, 'x'::text`); NULL for a routine without one. SPG left it NULL for
//! every routine. Like `pg_attrdef.adbin`, SPG keeps the expressions'
//! text there rather than PostgreSQL's node dump.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_routine_lists_its_defaults() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(
        &mut s,
        "CREATE FUNCTION fd(a int, b int DEFAULT 5, c text DEFAULT 'x') RETURNS int \
         LANGUAGE sql AS 'SELECT a + b'",
    );
    ok(
        &mut s,
        "CREATE FUNCTION fn0(a int) RETURNS int LANGUAGE sql AS 'SELECT a'",
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT pronargdefaults, pg_get_expr(proargdefaults, 0) FROM pg_proc \
             WHERE proname = 'fd'"
        ),
        "2|5, 'x'::text"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT proargdefaults IS NULL FROM pg_proc WHERE proname = 'fn0'"
        ),
        "t"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
