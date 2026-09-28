//! 9.2.0 — an undeclared constraint is named when it is created and keeps
//! that name.
//!
//! The name was derived from the table's and the columns' names every time
//! it was read, so renaming a column renamed its constraints: the published
//! 9.1.0 answers `nf_w_fkey` and `nm_y_key` below, and numbers the new
//! CHECK `nm_z_check1` against a name that is no longer there. The expected
//! list is PostgreSQL 18.6's, measured.

use crate::e2e_engine_handles_920::{cells, root, write};

#[test]
fn a_rename_leaves_the_constraint_names_alone() {
    let r = root();
    let mut a = r.connect();
    for sql in [
        "CREATE TABLE nm (a int CHECK (a > 0), b int UNIQUE, c int, CHECK (c > a))",
        "CREATE TABLE nf (x int REFERENCES nm (b))",
        "ALTER TABLE nm RENAME COLUMN a TO z",
        "ALTER TABLE nm RENAME COLUMN b TO y",
        "ALTER TABLE nf RENAME COLUMN x TO w",
        "ALTER TABLE nm ADD CHECK (z < 100)",
    ] {
        write(&mut a, sql);
    }
    assert_eq!(
        cells(
            &mut a,
            "SELECT string_agg(conname, ' ' ORDER BY conname) FROM pg_constraint \
             WHERE conrelid IN ('nm'::regclass, 'nf'::regclass) AND contype <> 'n'"
        ),
        "nf_x_fkey nm_a_check nm_b_key nm_check nm_z_check"
    );
}
