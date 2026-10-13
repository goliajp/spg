//! 9.2.0 — `(x).*` of a composite value: a column of a composite type,
//! one of a domain over it, a qualified column, or a cast to the type.
//! PostgreSQL 18.6 expands it into one column per field, in a derived
//! table too; SPG refused it as needing a function call, or as a call of
//! its own internal marker. Expected values are PostgreSQL 18.6's.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_composite_value_expands_into_its_fields() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE comp AS (a int, b text)",
        "CREATE DOMAIN dc AS comp",
        "CREATE TABLE tp (id int, c comp, d dc)",
        "INSERT INTO tp VALUES (1, ROW(1, 'x'), ROW(2, 'y')), (2, NULL, NULL)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT (c).* FROM tp ORDER BY id", "1|x\n|\n"),
        (
            "SELECT id, (tp.c).*, (d).* FROM tp ORDER BY id",
            "1|1|x|2|y\n2||||\n",
        ),
        ("SELECT (c).*, (c).a + 1 FROM tp WHERE id = 1", "1|x|2\n"),
        ("SELECT (x.c).* FROM tp x WHERE id = 1", "1|x\n"),
        ("SELECT (ROW(1, 'z')::comp).*", "1|z\n"),
        ("SELECT (ROW(3, 'w')::dc).*", "3|w\n"),
        (
            "SELECT (c).* FROM tp WHERE id = 1 UNION ALL SELECT (d).* FROM tp WHERE id = 1",
            "1|x\n2|y\n",
        ),
        (
            "SELECT * FROM (SELECT (c).* FROM tp) s ORDER BY 1",
            "1|x\n|\n",
        ),
        (
            "WITH w AS (SELECT (d).* FROM tp WHERE id = 1) SELECT b, a FROM w",
            "y|2\n",
        ),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
