//! 9.2.0 — `ALTER TABLE p ADD COLUMN IF NOT EXISTS c` on a parent that has
//! `c` says it skips and does nothing else: no child is touched, so no
//! `merging definition` NOTICE, no refusal over a child's column of another
//! type, no refusal of ONLY, and an inherited column stays not local. SPG
//! still took the column to every child. Expected answers are PostgreSQL
//! 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{PgMessage, field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

/// Each notice, error and completion a statement answered, in order.
fn answered(messages: &[PgMessage]) -> Vec<String> {
    let f = |m: &PgMessage, code| field(&m.body, code).unwrap_or_default();
    messages
        .iter()
        .filter_map(|m| match m.ty {
            b'N' | b'E' => Some(format!("{} {} {}", f(m, b'S'), f(m, b'C'), f(m, b'M'))),
            b'C' => Some(String::from("COMPLETE")),
            _ => None,
        })
        .collect()
}

fn skipped(col: &str, rel: &str) -> String {
    format!("NOTICE 42701 column \"{col}\" of relation \"{rel}\" already exists, skipping")
}

fn merging(col: &str, child: &str) -> String {
    format!("NOTICE 00000 merging definition of column \"{col}\" for child \"{child}\"")
}

#[test]
fn a_skipped_column_is_not_taken_to_the_children() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let done = || String::from("COMPLETE");
    for sql in [
        "CREATE TABLE c1 (a int)",
        "CREATE TABLE c2 (b int) INHERITS (c1)",
        "CREATE TABLE c4 (a int, z int, w int)",
    ] {
        ok(&mut s, sql);
    }
    let cases = [
        (
            "ALTER TABLE c1 ADD COLUMN IF NOT EXISTS a int",
            vec![skipped("a", "c1"), done()],
        ),
        (
            "ALTER TABLE c1 ADD COLUMN IF NOT EXISTS a text",
            vec![skipped("a", "c1"), done()],
        ),
        (
            "ALTER TABLE c1 ADD COLUMN IF NOT EXISTS a timestamp(7)",
            vec![skipped("a", "c1"), done()],
        ),
        (
            "ALTER TABLE c1 ADD COLUMN IF NOT EXISTS z int",
            vec![done()],
        ),
        (
            "ALTER TABLE c1 ADD COLUMN IF NOT EXISTS z int",
            vec![skipped("z", "c1"), done()],
        ),
        (
            "ALTER TABLE c2 ADD COLUMN IF NOT EXISTS z int",
            vec![skipped("z", "c2"), done()],
        ),
        ("ALTER TABLE c4 INHERIT c1", vec![done()]),
        (
            "ALTER TABLE c1 ADD COLUMN w int",
            vec![merging("w", "c4"), done()],
        ),
        (
            "ALTER TABLE c1 ADD COLUMN IF NOT EXISTS w int",
            vec![skipped("w", "c1"), done()],
        ),
        (
            "ALTER TABLE ONLY c1 ADD COLUMN IF NOT EXISTS a int",
            vec![skipped("a", "c1"), done()],
        ),
        (
            "ALTER TABLE ONLY c1 ADD COLUMN IF NOT EXISTS nn int",
            vec![String::from(
                "ERROR 42P16 column must be added to child tables too",
            )],
        ),
        (
            "ALTER TABLE c1 ADD COLUMN IF NOT EXISTS a int, ADD COLUMN IF NOT EXISTS a2 int",
            vec![skipped("a", "c1"), done()],
        ),
    ];
    for (sql, expected) in cases {
        assert_eq!(answered(&query(&mut s, sql)), expected, "{sql}");
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(c.relname || '.' || a.attname || ':' || a.attinhcount || \
             ':' || a.attislocal, ' ' ORDER BY c.relname, a.attnum) FROM pg_attribute a \
             JOIN pg_class c ON c.oid = a.attrelid \
             WHERE c.relname IN ('c1', 'c2', 'c4') AND a.attnum > 0"
        ),
        "c1.a:0:true c1.z:0:true c1.w:0:true c1.a2:0:true \
         c2.a:1:false c2.b:0:true c2.z:1:false c2.w:1:false c2.a2:1:false \
         c4.a:1:true c4.z:1:true c4.w:1:true c4.a2:1:false"
    );
    child.kill().unwrap();
}

/// The skipped column stays the parent's: dropping it there drops it from
/// the child too, which then reads only its own columns.
#[test]
fn a_skipped_column_leaves_the_child_inheriting_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE c1 (a int)",
        "CREATE TABLE c2 (b int) INHERITS (c1)",
        "ALTER TABLE c1 ADD COLUMN IF NOT EXISTS a int",
        "ALTER TABLE c1 DROP COLUMN a",
        "INSERT INTO c2 VALUES (5)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(attname, ',' ORDER BY attnum) FROM pg_attribute \
             WHERE attrelid = 'c2'::regclass AND attnum > 0 AND NOT attisdropped"
        ),
        "b"
    );
    assert_eq!(one(&mut s, "SELECT b FROM c2"), "5");
    child.kill().unwrap();
}
