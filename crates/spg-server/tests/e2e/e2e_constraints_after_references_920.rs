//! 9.2.0 — a column constraint may follow an inline REFERENCES, as on
//! PostgreSQL 18.6: `w int REFERENCES p(k) CHECK (w > 0)` was a syntax
//! error at CHECK, and so was NOT NULL, DEFAULT, UNIQUE, PRIMARY KEY or a
//! second REFERENCES after one. The column's constraints were read up to
//! REFERENCES and the foreign key after it ended the column.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn constraints_follow_an_inline_references() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    for sql in [
        "CREATE TABLE p(k int PRIMARY KEY)",
        "CREATE TABLE t1(k int PRIMARY KEY, w int REFERENCES p(k) CHECK (w > 0))",
        "CREATE TABLE t2(w int REFERENCES p(k) NOT NULL)",
        "CREATE TABLE t3(w int REFERENCES p(k) DEFAULT 1)",
        "CREATE TABLE t4(w int REFERENCES p(k) UNIQUE)",
        "CREATE TABLE t5(w int REFERENCES p(k) ON DELETE CASCADE CHECK (w > 0) NOT NULL DEFAULT 2)",
        "CREATE TABLE t7(w int CONSTRAINT fk7 REFERENCES p(k) CONSTRAINT ck7 CHECK (w > 0))",
        "CREATE TABLE t8(w int REFERENCES p(k) DEFERRABLE INITIALLY DEFERRED NOT NULL)",
        "CREATE TABLE t9(w int REFERENCES p(k) PRIMARY KEY)",
        "CREATE TABLE t10(w int REFERENCES p(k) REFERENCES p(k))",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(
            &mut s,
            "SELECT conrelid::regclass, conname, pg_get_constraintdef(oid) FROM pg_constraint \
             WHERE conrelid::regclass::text IN ('t1', 't3', 't4', 't5', 't7', 't8', 't9') \
             AND contype IN ('c', 'f', 'p', 'u') ORDER BY conrelid::regclass::text, conname"
        ),
        [
            "t1|t1_pkey|PRIMARY KEY (k)",
            "t1|t1_w_check|CHECK ((w > 0))",
            "t1|t1_w_fkey|FOREIGN KEY (w) REFERENCES p(k)",
            "t3|t3_w_fkey|FOREIGN KEY (w) REFERENCES p(k)",
            "t4|t4_w_fkey|FOREIGN KEY (w) REFERENCES p(k)",
            "t4|t4_w_key|UNIQUE (w)",
            "t5|t5_w_check|CHECK ((w > 0))",
            "t5|t5_w_fkey|FOREIGN KEY (w) REFERENCES p(k) ON DELETE CASCADE",
            "t7|ck7|CHECK ((w > 0))",
            "t7|fk7|FOREIGN KEY (w) REFERENCES p(k)",
            "t8|t8_w_fkey|FOREIGN KEY (w) REFERENCES p(k) DEFERRABLE INITIALLY DEFERRED",
            "t9|t9_pkey|PRIMARY KEY (w)",
            "t9|t9_w_fkey|FOREIGN KEY (w) REFERENCES p(k)",
        ]
    );
    assert_eq!(
        ok(
            &mut s,
            "SELECT table_name, is_nullable, column_default FROM information_schema.columns \
             WHERE table_name IN ('t2', 't3', 't5', 't8', 't9') AND column_name = 'w' \
             ORDER BY 1"
        ),
        [
            "t2|NO|NULL",
            "t3|YES|1",
            "t5|NO|2",
            "t8|NO|NULL",
            "t9|NO|NULL"
        ]
    );
    assert_eq!(
        ok(
            &mut s,
            "SELECT count(*) FROM pg_constraint WHERE conrelid = 't10'::regclass AND contype = 'f'"
        ),
        ["2"]
    );
    ok(&mut s, "INSERT INTO p VALUES (1)");
    ok(&mut s, "INSERT INTO t3 DEFAULT VALUES");
    assert_eq!(ok(&mut s, "SELECT w FROM t3"), ["1"]);
}
