//! 9.2.0 — a dump of a schema with user types restores. pg_dump tells an
//! array type it may skip by `typname[0] = '_'`; SPG answered NULL for any
//! subscript of a `name`, so every user type's array (`_mood`) was dumped
//! as a type of its own, a `CREATE TYPE ds1._mood (…)` the restore then
//! refused. A domain's CHECK over a composite was also written
//! `("VALUE").x`, and a domain's `conbin` was the text as typed. Expected
//! values are PostgreSQL 18.6's.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_user_types_array_is_known_as_one() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE mood AS ENUM ('ok')",
        "CREATE TYPE pair AS (x int, y text)",
        "CREATE DOMAIN pos AS int CHECK (VALUE > 0)",
        "CREATE DOMAIN dpair AS pair CHECK ((VALUE).x > 0)",
        "CREATE DOMAIN tx AS text CHECK (VALUE <> '' AND length(VALUE) < 9)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT typname, typname[0] = '_', typelem::regtype, typarray::regtype, typname[0] = '_' AND typelem != 0 AND (SELECT typarray FROM pg_type te WHERE oid = pg_type.typelem) = oid AS isarray FROM pg_type WHERE typname IN ('mood', '_mood', 'pair', '_pair', 'pos', '_pos', '_int4') ORDER BY 1",
            "_int4|t|integer|-|t\n_mood|t|mood|-|t\n_pair|t|pair|-|t\n_pos|t|pos|-|t\nmood|f|-|mood[]|f\npair|f|-|pair[]|f\npos|f|-|pos[]|f\n",
        ),
        (
            "SELECT ('abc'::name)[0], ('abc'::name)[1], ('abc'::name)[5] = '', ('abc'::name)[64] IS NULL, ('abc'::name)[-1] IS NULL, pg_typeof(('abc'::name)[0])",
            "a|b|t|t|t|\"char\"\n",
        ),
        (
            "SELECT conname, pg_get_constraintdef(oid) FROM pg_constraint WHERE contypid IN ('dpair'::regtype, 'pos'::regtype) ORDER BY 1",
            "dpair_check|CHECK (((VALUE).x > 0))\npos_check|CHECK ((VALUE > 0))\n",
        ),
        (
            "SELECT pg_get_expr(conbin, 0) FROM pg_constraint WHERE contypid = 'dpair'::regtype",
            "((VALUE).x > 0)\n",
        ),
        (
            "SELECT pg_get_expr(conbin, 0) FROM pg_constraint WHERE contypid = 'pos'::regtype",
            "(VALUE > 0)\n",
        ),
        (
            "SELECT pg_get_expr(conbin, 0), pg_get_constraintdef(oid) FROM pg_constraint WHERE contypid = 'tx'::regtype",
            "((VALUE <> ''::text) AND (length(VALUE) < 9))|CHECK (((VALUE <> ''::text) AND (length(VALUE) < 9)))\n",
        ),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
