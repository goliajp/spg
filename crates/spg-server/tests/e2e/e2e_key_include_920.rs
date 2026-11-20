//! A key's INCLUDE columns survive a restart, from the log and from a
//! checkpoint's image alike.

use crate::e2e_drop_column_920::{across_restarts, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_keys_include_columns_survive_a_restart() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "create table pk (id int, v text, w int, primary key (id) include (v, w))",
        "create table uq (x int, y int, unique (x) include (y))",
    ] {
        ok(&mut s, sql);
    }
    drop(s);
    let child = across_restarts(&dir, child, |s| {
        assert_eq!(
            ok(
                s,
                "select string_agg(pg_get_constraintdef(oid), '; ' order by conname) from pg_constraint \
                 where conrelid in ('pk'::regclass, 'uq'::regclass) and contype in ('p', 'u')"
            ),
            vec!["PRIMARY KEY (id) INCLUDE (v, w); UNIQUE (x) INCLUDE (y)"]
        );
    });
    let _guard = crate::common::ChildGuard(child);
}
