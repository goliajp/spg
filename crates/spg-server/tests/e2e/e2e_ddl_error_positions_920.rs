//! 9.2.0 — CREATE TABLE and CREATE INDEX point at what their expressions
//! cannot find, as PostgreSQL 18.6 does: a CHECK, a DEFAULT, a generated
//! column, a LIKE source, an index expression or predicate, a key's
//! column (at its UNIQUE / PRIMARY KEY). What the statement acts on (the
//! table, a REFERENCES target, a plain index column, an INHERITS parent)
//! has no position, and neither does anything in an ALTER TABLE.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_ddl_expression_points_at_what_it_cannot_find() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE dne_t (a int UNIQUE)");
    let col = "column \"nosuchcol\" does not exist";
    let key = "column \"nosuchcol\" named in key does not exist";
    let defcol = "cannot use column reference in DEFAULT expression";
    for (sql, msg, at) in [
        (
            "CREATE TABLE x1 (a int CHECK (nosuchcol > 0))",
            col,
            Some("nosuchcol"),
        ),
        (
            "CREATE TABLE x3 (a int DEFAULT nosuchfn())",
            "function nosuchfn() does not exist",
            Some("nosuchfn"),
        ),
        (
            "CREATE TABLE x5 (a int GENERATED ALWAYS AS (nosuchcol + 1) STORED)",
            col,
            Some("nosuchcol"),
        ),
        (
            "CREATE TABLE x6 (LIKE nosuch_t)",
            "relation \"nosuch_t\" does not exist",
            Some("nosuch_t"),
        ),
        (
            "CREATE TABLE x8 (a int, UNIQUE (nosuchcol))",
            key,
            Some("UNIQUE"),
        ),
        (
            "CREATE TABLE x9 (a int, PRIMARY KEY (nosuchcol))",
            key,
            Some("PRIMARY"),
        ),
        (
            "CREATE TABLE x10 (a int) PARTITION BY RANGE (nosuchcol)",
            "column \"nosuchcol\" named in partition key does not exist",
            Some("nosuchcol"),
        ),
        (
            "CREATE INDEX ON dne_t ((nosuchcol + 1))",
            col,
            Some("nosuchcol"),
        ),
        (
            "CREATE INDEX ON dne_t (a) WHERE nosuchcol > 0",
            col,
            Some("nosuchcol"),
        ),
        (
            "CREATE INDEX ON dne_t (lower(nosuchcol))",
            col,
            Some("nosuchcol"),
        ),
        (
            "CREATE INDEX ON dne_t (nosuchfn(a))",
            "function nosuchfn(integer) does not exist",
            Some("nosuchfn"),
        ),
        (
            "CREATE TABLE x7 (a int REFERENCES nosuch_t)",
            "relation \"nosuch_t\" does not exist",
            None,
        ),
        (
            "CREATE TABLE x11 () INHERITS (nosuch_t)",
            "relation \"nosuch_t\" does not exist",
            None,
        ),
        ("CREATE INDEX ON dne_t (nosuchcol)", col, None),
        (
            "CREATE INDEX ON nosuch_t (a)",
            "relation \"nosuch_t\" does not exist",
            None,
        ),
        ("ALTER TABLE dne_t ADD CHECK (nosuchcol > 0)", col, None),
        ("ALTER TABLE dne_t ADD UNIQUE (nosuchcol)", key, None),
        (
            "CREATE TABLE d1 (a int DEFAULT nosuchcol)",
            defcol,
            Some("nosuchcol"),
        ),
        (
            "CREATE TABLE d4 (a int DEFAULT dne_t.a)",
            defcol,
            Some("dne_t.a"),
        ),
        (
            "ALTER TABLE dne_t ALTER COLUMN a SET DEFAULT a",
            defcol,
            None,
        ),
        (
            "SELECT * FROM dne_t FOR UPDATE OF zz",
            "relation \"zz\" in FOR UPDATE clause not found in FROM clause",
            Some("zz"),
        ),
        (
            "CREATE TABLE c1 (x int REFERENCES dne_t(nosuch))",
            "column \"nosuch\" referenced in foreign key constraint does not exist",
            None,
        ),
        (
            "CREATE TABLE c3 (x int, y int, FOREIGN KEY (x, y) REFERENCES dne_t(a))",
            "number of referencing and referenced columns for foreign key disagree",
            None,
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'M').as_deref(), Some(msg), "{sql}");
        let want = at.map(|w| (sql.find(w).unwrap() + 1).to_string());
        assert_eq!(field(&e.body, b'P'), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
