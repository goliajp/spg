//! `current_setting` where a statement's values are not computed by the
//! general evaluator: an INSERT's VALUES, and a PL/pgSQL body. Both
//! answered the parameter's default, whatever the session or the
//! function's SET clause had set. Expected values are PostgreSQL 18.6's.

use crate::e2e_table_locks_920::{ok, q, unique_dir};

#[test]
fn values_and_plpgsql_read_the_sessions_settings() {
    let dir = unique_dir();
    let (child, mut s) = crate::e2e_drop_column_920::start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create table w (v text)",
        "set work_mem = '6MB'",
        "insert into w values (current_setting('work_mem')), ('lit')",
        "insert into w values (upper(current_setting('work_mem')) || 'x')",
        "create function rd() returns text language plpgsql as \
         $$ declare x int := 1; begin x := x + 1; return current_setting('work_mem') || x; end $$",
        "create function wr() returns text language plpgsql set work_mem = '11MB' as \
         $$ begin insert into w values (current_setting('work_mem') || '?'); \
         return current_setting('work_mem'); end $$",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("select rd()", &["6MB2"][..]),
        ("select wr(), current_setting('work_mem')", &["11MB|6MB"]),
        (
            "select v from w order by v",
            &["11MB?", "6MB", "6MBx", "lit"],
        ),
    ] {
        assert_eq!(q(&mut s, sql).unwrap(), want, "{sql}");
    }
}
