//! 9.2.0 — a column may be declared an array of an object-identifier alias
//! type (`regclass[]`, `regrole[]`, …), its text is read against the
//! catalog and the roles, and each element reads as its object's name now,
//! as on PostgreSQL.
//!
//! `CREATE TABLE ra (cs regclass[])` was a syntax error, and `pg_type` had
//! no `_regclass` or any reg* array but `_regproc` and `_regtype`, so
//! `format_type(2210, NULL)` answered `???`. Expected values are
//! PostgreSQL 18.6's for the same statements.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_reg_array_column_stores_oids_and_reads_names() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE ROLE rr",
        "CREATE TABLE t1 (a int)",
        "CREATE TABLE t2 (b int)",
        "CREATE TABLE ra (id int, cs regclass[], ts regtype[], ps regproc[], \
         ns regnamespace[], rs regrole[])",
        "INSERT INTO ra VALUES (1, '{t1,t2}', '{int4,text}', '{now}', '{public,pg_catalog}', '{rr}')",
        "INSERT INTO ra (id, cs) VALUES (2, ARRAY['t1'::regclass])",
        "UPDATE ra SET ts = '{bool}' WHERE id = 2",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err(&mut s, "INSERT INTO ra VALUES (3, '{nosuch}')"),
        "42P01 relation \"nosuch\" does not exist"
    );
    assert_eq!(
        ok(&mut s, "SELECT id, cs, ts, ps, ns, rs FROM ra ORDER BY id"),
        [
            "1|{t1,t2}|{integer,text}|{now}|{public,pg_catalog}|{rr}",
            "2|{t1}|{boolean}|NULL|NULL|NULL"
        ]
    );
    for (sql, want) in [
        (
            "SELECT cs[1], cs[2]::oid = 't2'::regclass::oid, pg_typeof(cs), pg_typeof(cs[1]), \
             't1'::regclass = ANY(cs) FROM ra WHERE id = 1",
            "t1|t|regclass[]|regclass|t",
        ),
        (
            "SELECT string_agg(format_type(atttypid, atttypmod), ',' ORDER BY attnum) \
             FROM pg_attribute WHERE attrelid = 'ra'::regclass AND attnum > 1",
            "regclass[],regtype[],regproc[],regnamespace[],regrole[]",
        ),
        (
            "SELECT format_type(2210, NULL), 4097::regtype, 'regclass[]'::regtype::oid",
            "regclass[]|regrole[]|2210",
        ),
        (
            "SELECT (SELECT typarray FROM pg_type WHERE typname = 'regclass')::text || '|' \
             || (SELECT typinput::text FROM pg_type WHERE typname = '_regclass')",
            "2210|array_in",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "ALTER TABLE t1 RENAME TO t1x");
    assert_eq!(one(&mut s, "SELECT cs FROM ra WHERE id = 1"), "{t1x,t2}");
    child.kill().unwrap();
    child.wait().unwrap();
}
