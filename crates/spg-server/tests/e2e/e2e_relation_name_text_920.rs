//! 9.2.0 — a relation named by text, to `::regclass` or `pg_get_viewdef`,
//! is read as PostgreSQL 18.6 reads it: dotted names, each quoted or not,
//! with spaces around the dots. `pg_get_viewdef('select a from hn'::text)`
//! answered NULL where PostgreSQL refuses the name, a name of no relation
//! was NULL rather than refused, and `'public . hv'::regclass` was not
//! found.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn a_relation_named_by_text_is_read_as_regclass_input() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create table hn (a int)");
    ok(&mut s, "create view hv as select a from hn");
    let body = " SELECT a\n   FROM hn;";
    for name in ["hv", " HV ", "public . hv", "\"hv\""] {
        let sql = format!("select pg_get_viewdef('{name}'::text)");
        assert_eq!(ok(&mut s, &sql), [body], "{sql}");
        let sql = format!("select '{name}'::text::regclass");
        assert_eq!(ok(&mut s, &sql), ["hv"], "{sql}");
    }
    assert_eq!(ok(&mut s, "select pg_get_viewdef('hn'::text)"), ["NULL"]);
    for (name, want) in [
        ("select a from hn", "42602 invalid name syntax"),
        ("", "42602 invalid name syntax"),
        ("a..b", "42602 invalid name syntax"),
        (
            "a.b.c.d",
            "42601 improper relation name (too many dotted names): a.b.c.d",
        ),
        ("nosuch", "42P01 relation \"nosuch\" does not exist"),
    ] {
        let sql = format!("select pg_get_viewdef('{name}'::text)");
        assert_eq!(err_detail(&mut s, &sql).0, want, "{sql}");
        if !name.starts_with('n') {
            let sql = format!("select '{name}'::text::regclass");
            assert_eq!(err_detail(&mut s, &sql).0, want, "{sql}");
        }
    }
}
