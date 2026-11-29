//! 9.2.0 — a composite type's field keeps its declared collation across a
//! restart, from the log and from a checkpoint's image. The answers are
//! PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::{across_restarts, start};
use crate::e2e_table_locks_920::unique_dir;

const RUN: &[(&str, &str)] = &[
    (
        "CREATE TYPE cc AS (x text COLLATE \"C\", y varchar(3) COLLATE \"POSIX\", z text)",
        "",
    ),
    ("ALTER TYPE cc ADD ATTRIBUTE w text COLLATE \"C\"", ""),
];

const KEPT: &[(&str, &str)] = &[(
    "SELECT string_agg(attname || ':' || attcollation, ',' ORDER BY attnum) \
     FROM pg_attribute WHERE attrelid = 'cc'::regclass AND attnum > 0",
    "x:950,y:951,z:100,w:950",
)];

#[test]
fn a_composite_field_keeps_its_collation_across_restarts() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    check(&mut s, RUN);
    let mut child = across_restarts(&dir, child, |s| check(s, KEPT));
    child.kill().unwrap();
    child.wait().unwrap();
}
