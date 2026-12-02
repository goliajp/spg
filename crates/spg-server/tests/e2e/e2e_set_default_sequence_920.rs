//! 9.2.0 — `SET c = DEFAULT` of a column a sequence numbers, in a
//! transaction and across a crash. Outside a transaction it failed (a null
//! value); in one it ran beside readers, which a sequence may not.

use crate::common::ChildGuard;
use crate::e2e_drop_column_920::{across_restarts, reconnect, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_default_drawn_by_an_update_survives_a_crash() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    // one table without a key, whose rows are logged another way
    for t in ["kd", "nk"] {
        let key = if t == "kd" { "PRIMARY KEY" } else { "" };
        ok(&mut s, &format!("CREATE TABLE {t} (a INT {key}, s SERIAL)"));
        ok(&mut s, &format!("INSERT INTO {t} (a) VALUES (1), (2)"));
        ok(&mut s, "BEGIN");
        ok(&mut s, &format!("UPDATE {t} SET s = DEFAULT WHERE a = 1"));
        ok(&mut s, "COMMIT");
        // past the sequence, and then a statement that gives its row up
        ok(&mut s, &format!("UPDATE {t} SET s = 77 WHERE a = 2"));
        ok(&mut s, "BEGIN");
        ok(&mut s, &format!("INSERT INTO {t} (a) VALUES (3)"));
        ok(&mut s, "ROLLBACK");
        ok(&mut s, &format!("INSERT INTO {t} (a) VALUES (4)"));
    }
    drop(s);
    let child = across_restarts(&dir, child, |s| {
        for t in ["kd", "nk"] {
            let rows = ok(s, &format!("SELECT s FROM {t} ORDER BY a"));
            assert_eq!(rows, ["3", "77", "5"], "{t}");
        }
    });
    let _guard = ChildGuard(child);
    let mut s = reconnect(&dir);
    for t in ["kd", "nk"] {
        ok(&mut s, &format!("INSERT INTO {t} (a) VALUES (9)"));
        let next = ok(&mut s, &format!("SELECT s FROM {t} WHERE a = 9"));
        assert_eq!(next, ["6"], "{t}");
    }
}
