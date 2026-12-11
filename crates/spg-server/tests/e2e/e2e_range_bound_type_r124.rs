//! A bound of a built-in range or multirange is of the range's element
//! type over both protocols: `lower(int4range(1, 3)) + 1` is `2`, and a
//! statement's Describe names the element type (int4 23, int8 20, numeric
//! 1700, date 1082, timestamp 1114, timestamptz 1184). SPG described text
//! and refused `text + integer`. Expected values are PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_from_item_describe_wire_v7410::describe_and_run;
use crate::e2e_range_arrays_920::described_oids;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_range_bound_is_described_as_the_element_type() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "create table rb (a int4range, b int8range, n numrange, d daterange, \
                 t tsrange, z tstzrange, m int4multirange)",
                "",
            ),
            (
                "insert into rb values (int4range(1, 3), int8range(10, 20), \
                 numrange(1.5, 2.5), daterange('2020-01-01', '2020-02-01'), \
                 tsrange('2020-01-01', '2020-02-01'), \
                 tstzrange('2020-01-01', '2020-02-01'), int4multirange(int4range(1, 3)))",
                "",
            ),
            (
                "select lower(int4range(1, 3)) + 1, pg_typeof(lower(int4range(1, 3)))",
                "2|integer",
            ),
            (
                "select lower(a) + 1, upper(b) + 1, lower(n) + 1, upper(d) - 1, upper(m) * 2 from rb",
                "2|21|2.5|2020-01-31|6",
            ),
            ("select pg_typeof(null::int4range)::oid", "3904"),
        ],
    );
    let sql = "select lower(a), upper(b), lower(n), upper(d), lower(t), upper(z), lower(m), \
               lower(int4range(1, 3)) + 1, lower('empty'::int4range) from rb";
    assert_eq!(
        described_oids(&mut s, sql),
        [23, 20, 1700, 1082, 1114, 1184, 23, 23, 23],
        "{sql}"
    );
    let got = describe_and_run(&mut s, "select lower(a) + 1 from rb", &[]);
    assert_eq!(got.oids, [23]);
    assert_eq!(got.rows, ["2"]);
    let got = describe_and_run(&mut s, "select upper($1::int8range) + 1", &["[1,5)"]);
    assert_eq!(got.oids, [20]);
    assert_eq!(got.rows, ["6"]);
}
