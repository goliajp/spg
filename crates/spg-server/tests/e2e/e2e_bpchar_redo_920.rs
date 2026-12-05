//! 9.2.0 — a `char(n)` value logged by row comes back from crash recovery
//! as `char(n)`. The row log wrote it with text's tag, so after a kill
//! without a checkpoint a keyed table's `c || ':'` kept the padding, `c =
//! 'a'` and `c::text = 'a'` found nothing, and a second `'a  '` went in
//! past the primary key. A keyless table rides along. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{across_restarts, err, one, reconnect, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_char_value_keeps_its_type_through_crash_recovery() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE cu (c char(4) PRIMARY KEY, v int)",
        "CREATE TABLE ck (c char(4), v int)",
        "CREATE TABLE cl (c char(4) COLLATE \"en_US.utf8\", v int PRIMARY KEY)",
        "INSERT INTO cu VALUES ('a', 9), ('b', 1)",
        "INSERT INTO ck VALUES ('a', 9), ('bc', 2)",
        "INSERT INTO cl VALUES ('a', 9)",
    ] {
        ok(&mut s, sql);
    }
    drop(s);
    let check = |s: &mut _| {
        for (sql, want) in [
            (
                "SELECT string_agg(concat_ws('|', c || ':' || v, length(c), octet_length(c)), ',' \
                 ORDER BY v) FROM cu",
                "b:1|1|4,a:9|1|4",
            ),
            (
                "SELECT concat_ws('|', (SELECT count(*) FROM cu WHERE c::text = 'a'), \
                 (SELECT count(*) FROM cu WHERE c = 'a'), (SELECT count(*) FROM cu WHERE c = 'a '::text))",
                "1|1|0",
            ),
            (
                "SELECT string_agg(concat_ws('|', c || ':' || v, length(c)), ',' ORDER BY v) FROM ck",
                "bc:2|2,a:9|1",
            ),
            (
                "SELECT concat_ws('|', (SELECT count(*) FROM ck WHERE c::text = 'a'), \
                 (SELECT count(*) FROM ck WHERE c = 'a   '), (SELECT count(*) FROM ck WHERE c = 'bc'::text))",
                "1|1|1",
            ),
            (
                "SELECT concat_ws('|', c || ':' || v, length(c), c::text = 'a', c = 'a ') FROM cl",
                "a:9|1|t|t",
            ),
        ] {
            assert_eq!(one(s, sql), want, "{sql}");
        }
        let e = err(s, "INSERT INTO cu VALUES ('a  ', 1)");
        assert!(e.contains("23505"), "{e}");
    };
    let mut child = across_restarts(&dir, child, check);
    // the rows now come from the checkpoint; an update and a delete keyed
    // by a char value are replayed against them
    let mut s = reconnect(&dir);
    ok(&mut s, "UPDATE cu SET v = 10 WHERE c = 'b'");
    ok(&mut s, "DELETE FROM cu WHERE c = 'a'");
    child.kill().unwrap();
    child.wait().unwrap();
    let (mut child, mut s) = start(&dir);
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(c || ':' || v, ',' ORDER BY c) FROM cu"
        ),
        "b:10"
    );
    let _ = child.kill();
    let _ = child.wait();
}
