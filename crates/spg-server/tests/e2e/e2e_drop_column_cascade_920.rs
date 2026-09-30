//! 9.2.0 — `DROP COLUMN … CASCADE` takes the views that read the column.

use crate::e2e_drop_column_920::one;
use crate::e2e_table_locks_920::{connect, spawn, unique_dir};

/// It left them in place, reading a column that was gone. PostgreSQL
/// 18.6's notice, oldest first.
#[test]
fn a_cascade_takes_the_views_reading_the_column() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let mut s = crate::e2e_error_position_900::open(&addr);
    for sql in [
        "CREATE TABLE tv (id int, x text)",
        "CREATE VIEW vtv AS SELECT x FROM tv",
        "CREATE VIEW vid AS SELECT id FROM tv",
        "CREATE MATERIALIZED VIEW mtv AS SELECT x FROM tv",
    ] {
        crate::e2e_error_position_900::run(&mut s, sql);
    }
    let msgs = crate::e2e_error_position_900::query(&mut s, "ALTER TABLE tv DROP COLUMN x CASCADE");
    let notice: Vec<String> = msgs
        .iter()
        .filter(|m| m.ty == b'N')
        .filter_map(|m| crate::e2e_error_position_900::field(&m.body, b'D'))
        .collect();
    assert_eq!(
        notice,
        ["drop cascades to view vtv\ndrop cascades to materialized view mtv"]
    );
    let mut s = connect(&addr);
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(relname, ',' ORDER BY relname) FROM pg_class \
             WHERE relname IN ('vtv', 'vid', 'mtv')"
        ),
        "vid"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
