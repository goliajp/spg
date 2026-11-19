//! Writing to fields of a composite column, as PostgreSQL 18.6 takes it:
//! an INSERT column list names fields (`(id, c.a, c.b)`), from VALUES or a
//! SELECT; a field target the column cannot take is refused before a row
//! is read, with PostgreSQL's position; `SET w.id` names a column `w`
//! under PostgreSQL, with its HINT; and a row written into a composite
//! column, or cast to one, takes any value into a string field by its
//! text. Expected values are PostgreSQL 18.6's, positions 1-based.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_operator_refusal_920::simple;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_insert_writes_fields_of_a_composite_column() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create type ct as (a int, b text)",
        "create table w (id int, c ct)",
        "insert into w (id, c.a, c.b) values (1, 5, 'x')",
        "insert into w (id, c.b) values (2, 'only b'), (3, null)",
        "insert into w (c.a, c.a) values (1, 2)",
        "insert into w (id, c.a) select 9, 2",
        "insert into w values (4, row(1, 2))",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(&mut s, "select id, c from w order by id"),
        vec![
            "1|(5,x)",
            "2|(,\"only b\")",
            "3|(,)",
            "4|(1,2)",
            "9|(2,)",
            "NULL|(2,)"
        ]
    );
    assert_eq!(
        ok(
            &mut s,
            "select row(1, 2)::ct, row(1, true)::ct, row(1, '2020-01-02'::date)::ct"
        ),
        vec!["(1,2)|(1,true)|(1,2020-01-02)"]
    );
    let refused = |code: &str, at: usize| Some((String::from(code), Some(at)));
    for (sql, want) in [
        ("insert into w (w.id) values (4)", refused("42703", 16)),
        (
            "insert into w (id, c.nosuch) values (5, 1)",
            refused("42703", 20),
        ),
        ("insert into w (id.x) values (5)", refused("42804", 16)),
        ("insert into w (zz.x) values (5)", refused("42703", 16)),
        (
            "insert into w (c.a, c) values (1, null)",
            refused("42701", 21),
        ),
        (
            "insert into w (c, c.a) values (null, 1)",
            refused("42701", 19),
        ),
        ("update w set c.nosuch = 1", refused("42703", 14)),
        ("update w set id.x = 1", refused("42804", 14)),
        ("update w set w.id = 2 where id = 99", refused("42703", 14)),
    ] {
        assert_eq!(simple(&mut s, sql), want, "{sql}");
    }
    let msgs = query(&mut s, "update w set w.id = 2 where id = 99");
    let e = msgs.iter().find(|m| m.ty == b'E').expect("refused");
    assert_eq!(
        field(&e.body, b'H').as_deref(),
        Some("SET target columns cannot be qualified with the relation name.")
    );
}
