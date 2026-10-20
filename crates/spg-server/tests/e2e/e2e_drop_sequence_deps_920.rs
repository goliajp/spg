//! 9.2.0 — `DROP SEQUENCE … CASCADE` tells the client what went with the
//! sequence, in PostgreSQL 18.6's words, and what went stays gone across a
//! crash and a checkpoint.

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn cascade_says_what_it_takes_and_it_stays_gone() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE SEQUENCE m",
        "CREATE VIEW mv AS SELECT last_value FROM m",
        "CREATE TABLE mt (a int DEFAULT nextval('m'), b int)",
    ] {
        ok(&mut s, sql);
    }
    let sql = "DROP SEQUENCE m CASCADE";
    let msgs = query(&mut s, sql);
    let n = msgs.iter().find(|m| m.ty == b'N').expect(sql);
    assert_eq!(
        field(&n.body, b'M').as_deref(),
        Some("drop cascades to 2 other objects")
    );
    assert_eq!(
        field(&n.body, b'D').as_deref(),
        Some("drop cascades to view mv\ndrop cascades to default value for column a of table mt")
    );
    let mut child = across_restarts(&dir, child, |s| {
        ok(s, "INSERT INTO mt (b) VALUES (1)");
        assert_eq!(one(s, "SELECT count(*) FROM mt WHERE a IS NULL"), "1");
        let views = "SELECT count(*) FROM pg_class WHERE relname = 'mv'";
        assert_eq!(one(s, views), "0");
        ok(s, "DELETE FROM mt");
    });
    let mut s = crate::e2e_drop_column_920::reconnect(&dir);
    ok(&mut s, "CREATE SEQUENCE y");
    ok(&mut s, "CREATE TABLE yt (a int DEFAULT nextval('y'))");
    let msgs = query(&mut s, "DROP SEQUENCE y CASCADE");
    let n = msgs.iter().find(|m| m.ty == b'N').expect("a notice");
    let only = "drop cascades to default value for column a of table yt";
    assert_eq!(field(&n.body, b'M').as_deref(), Some(only));
    assert_eq!(field(&n.body, b'D'), None);
    child.kill().unwrap();
    child.wait().unwrap();
}
