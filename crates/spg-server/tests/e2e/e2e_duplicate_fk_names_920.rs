//! 9.2.0 — two unnamed foreign keys on the same columns are named
//! `e_w_fkey` and `e_w_fkey1`, as on PostgreSQL 18.6; both were
//! `e_w_fkey`, so a dump carried two constraints of one name and its
//! restore failed on the second. The suffix also steps past a CHECK or
//! UNIQUE that already holds the name, and a name stays when an earlier
//! key is dropped.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn unnamed_foreign_keys_get_distinct_names() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    for sql in [
        "CREATE TABLE p(k int PRIMARY KEY, j int UNIQUE)",
        "CREATE TABLE e(w int, FOREIGN KEY (w) REFERENCES p(k), FOREIGN KEY (w) REFERENCES p(k))",
        "CREATE TABLE f(w int REFERENCES p(k))",
        "ALTER TABLE f ADD FOREIGN KEY (w) REFERENCES p(j)",
        "ALTER TABLE f ADD FOREIGN KEY (w) REFERENCES p(k)",
        "CREATE TABLE i(w int, CONSTRAINT i_w_fkey CHECK (w > 0), FOREIGN KEY (w) REFERENCES p(k))",
        "CREATE TABLE j(w int, CONSTRAINT j_w_fkey UNIQUE (w), FOREIGN KEY (w) REFERENCES p(k))",
    ] {
        ok(&mut s, sql);
    }
    let names = "SELECT conrelid::regclass::text, conname, contype FROM pg_constraint \
                 WHERE conrelid::regclass::text IN ('e', 'f', 'i', 'j') AND contype <> 'n' \
                 ORDER BY 1, 2";
    assert_eq!(
        ok(&mut s, names),
        [
            "e|e_w_fkey|f",
            "e|e_w_fkey1|f",
            "f|f_w_fkey|f",
            "f|f_w_fkey1|f",
            "f|f_w_fkey2|f",
            "i|i_w_fkey|c",
            "i|i_w_fkey1|f",
            "j|j_w_fkey|u",
            "j|j_w_fkey1|f",
        ]
    );
    ok(&mut s, "ALTER TABLE f DROP CONSTRAINT f_w_fkey");
    assert_eq!(
        ok(
            &mut s,
            "SELECT conname FROM pg_constraint WHERE conrelid = 'f'::regclass AND contype = 'f' \
             ORDER BY 1"
        ),
        ["f_w_fkey1", "f_w_fkey2"]
    );
}
