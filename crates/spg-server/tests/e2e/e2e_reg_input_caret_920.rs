//! 9.2.0 — a reg* literal its type's input refuses is pointed at, as
//! PostgreSQL 18.6 points at it: a name of bad syntax or of too many
//! parts, and a quoted name nothing has. SPG gave these no position, as
//! it gives none to a RAISE, which still has none.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{at, refused};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_refused_reg_literal_is_pointed_at() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(
        &mut s,
        "create function pf(x int) returns int language sql as 'select $1'",
    );
    for (sql, literal, code) in [
        ("select 'a b'::regclass", "'a b'", "42602"),
        ("select 'x.y.z.w'::regclass", "'x.y.z.w'", "42601"),
        ("select '\"NoSuch\"'::regclass", "'\"NoSuch\"'", "42P01"),
        ("select '\"NoSuch\"'::regproc", "'\"NoSuch\"'", "42883"),
        ("select 'a b'::regproc", "'a b'", "42602"),
        ("select 'x.y.z.w'::regproc", "'x.y.z.w'", "42601"),
        (
            "select '\"PF\"(int)'::regprocedure",
            "'\"PF\"(int)'",
            "42883",
        ),
        // the literal refused, not the first one
        (
            "select 'pg_class'::regclass, 'a b'::regclass",
            "'a b'",
            "42602",
        ),
    ] {
        let (got, _, position) = refused(&mut s, sql);
        assert_eq!(got, code, "{sql}");
        assert_eq!(position, Some(at(sql, literal)), "{sql}");
    }
    // a RAISE states its own code and has no position
    let (_, _, position) = refused(
        &mut s,
        "do $$ begin raise exception 'invalid name syntax'; end $$",
    );
    assert_eq!(position, None);
}
