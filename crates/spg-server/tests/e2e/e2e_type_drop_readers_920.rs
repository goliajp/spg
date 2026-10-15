//! 9.2.0 — `DROP TYPE` names the views reading a column the drop takes.
//!
//! A column of the type goes with it under CASCADE, and with it every view
//! reading that column. PostgreSQL 18.6 lists those views in the refusal,
//! each after its column, and in the one CASCADE notice; SPG listed none,
//! and under CASCADE sent a second notice for them. A view that casts to
//! the type is listed once, for itself, and a materialized view's stored
//! column is not a table's. Expected values are PostgreSQL 18.6's.

use crate::e2e_collations_920::notices;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn a_view_reading_a_dropped_column_is_listed_after_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE st AS ENUM ('x')",
        "CREATE TABLE tc (c st, k int)",
        "CREATE MATERIALIZED VIEW mv2 AS SELECT c FROM tc",
        "CREATE VIEW v3 AS SELECT c FROM tc",
        "CREATE VIEW vb AS SELECT c, 'x'::st AS e FROM tc",
        "CREATE DOMAIN dst AS st",
        "CREATE TABLE td (d dst)",
        "CREATE VIEW vd AS SELECT d FROM td",
    ] {
        ok(&mut s, sql);
    }
    let (msg, detail) = err_detail(&mut s, "DROP TYPE st");
    assert_eq!(
        msg,
        "2BP01 cannot drop type st because other objects depend on it"
    );
    assert_eq!(
        detail,
        "column c of table tc depends on type st\n\
         materialized view mv2 depends on column c of table tc\n\
         view v3 depends on column c of table tc\n\
         view vb depends on type st\n\
         type dst depends on type st\n\
         column d of table td depends on type dst\n\
         view vd depends on column d of table td"
    );
    assert_eq!(
        notices(&mut s, "DROP TYPE st CASCADE"),
        [(
            String::from("drop cascades to 7 other objects"),
            String::from(
                "drop cascades to column c of table tc\n\
                 drop cascades to materialized view mv2\n\
                 drop cascades to view v3\n\
                 drop cascades to view vb\n\
                 drop cascades to type dst\n\
                 drop cascades to column d of table td\n\
                 drop cascades to view vd"
            )
        )]
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(relname, ',' ORDER BY relname) FROM pg_class \
             WHERE relname IN ('mv2', 'v3', 'vb', 'vd', 'tc', 'td')"
        ),
        "tc,td"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
