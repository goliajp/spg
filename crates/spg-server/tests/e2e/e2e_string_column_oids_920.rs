//! A varchar or char result is described as varchar (1043) or bpchar
//! (1042) with its length, as PostgreSQL describes it, not as text; a CASE
//! or COALESCE keeps a length only when every input has it, and NULLIF
//! reads a varchar as text. Expected values are PostgreSQL 18.6's.

use crate::e2e_array_type_oids_v7400::column_type_oids;
use crate::e2e_derived_column_types_920::described_typmods;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn string_columns_carry_their_own_type() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(
        &mut s,
        "create table tm (a varchar(4), b varchar(4), c varchar(6), e char(3), n name)",
    );
    let sql = "select a, e, n, a::text, case when a = 'x' then a else b end, \
               case when a = 'x' then a else c end, case when a = 'x' then a else null end, \
               coalesce(a, b), nullif(a, b), case when a = 'x' then e else 'q' end, \
               'z'::varchar(2) from tm";
    assert_eq!(
        column_type_oids(&mut s, sql),
        vec![1043, 1042, 19, 25, 1043, 1043, 1043, 1043, 25, 1042, 1043]
    );
    assert_eq!(
        described_typmods(&mut s, sql),
        vec![8, 7, -1, -1, 8, -1, -1, 8, -1, -1, 6]
    );
}
