//! 9.2.0 — a built-in table function called LATERAL reads an outer column
//! with the column's type, as PostgreSQL 18.6 does. The outer value used
//! to arrive as an untyped literal, so `lateral each(t.h)` over a text
//! column took the text as an hstore once the extension was installed,
//! where PostgreSQL names no `each(text)`.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn a_lateral_table_function_reads_an_outer_column_with_its_type() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create table lt (id int, s text)");
    ok(&mut s, "insert into lt values (1, 'a=>1')");
    let each = "select * from lt, lateral each(lt.s)";
    let missing = "42883 function each(text) does not exist";
    assert_eq!(err_detail(&mut s, each).0, missing);
    ok(&mut s, "create extension hstore");
    assert_eq!(err_detail(&mut s, each).0, missing);
    ok(&mut s, "insert into lt values (2, 'x,y')");
    assert_eq!(
        ok(
            &mut s,
            "select id, x from lt, lateral regexp_split_to_table(lt.s, ',') x \
             where id = 2 order by 2"
        ),
        ["2|x", "2|y"]
    );
}
