//! 9.2.0 — a CASE whose first branch is a bare NULL is typed by the branches
//! that have a type, as on PostgreSQL 18.6: `CASE WHEN c THEN NULL ELSE 1
//! END` is integer. SPG typed it by the first branch and described it as
//! text, so a client decoded the column as text, CREATE TABLE AS made a
//! text column, and `array_agg` of it did not know it was stacking arrays.

use crate::common;
use crate::e2e_array_type_oids_v7400::row_description;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_from_item_describe_wire_v7410::{describe_and_run, server};

#[test]
fn a_null_branch_takes_the_others_type() {
    let (raw, mut s) = server();
    let _guard = common::ChildGuard(raw);
    let cols = row_description(
        &mut s,
        "SELECT CASE WHEN true THEN NULL ELSE 1 END AS a, \
         CASE WHEN true THEN NULL WHEN false THEN NULL ELSE now() END AS b, \
         CASE 1 WHEN 1 THEN NULL ELSE 2.5 END AS d, \
         CASE WHEN false THEN NULL ELSE ARRAY[2] END AS e, \
         CASE WHEN true THEN NULL END AS c",
    );
    // int4, timestamptz, numeric, int4[], text
    let oids: Vec<u32> = cols.iter().map(|c| c.1).collect();
    assert_eq!(oids, [23, 1184, 1700, 1007, 25]);
    describe_and_run(
        &mut s,
        "CREATE TABLE tc AS SELECT CASE WHEN true THEN NULL ELSE 1 END AS a",
        &[],
    );
    let got = describe_and_run(
        &mut s,
        "SELECT format_type(atttypid, atttypmod) FROM pg_attribute \
         WHERE attrelid = 'tc'::regclass AND attname = 'a'",
        &[],
    );
    assert_eq!(got.rows, ["integer"]);
    // array_agg now sees an array argument and refuses the NULL
    let sql = "SELECT g, array_agg(d) FROM (SELECT g, CASE WHEN g = 7 THEN NULL \
               ELSE ARRAY[g] END AS d FROM generate_series(6, 8) g) s GROUP BY g";
    let msgs = query(&mut s, sql);
    let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
    assert_eq!(
        field(&e.body, b'M').unwrap_or_default(),
        "cannot accumulate null arrays"
    );
}
