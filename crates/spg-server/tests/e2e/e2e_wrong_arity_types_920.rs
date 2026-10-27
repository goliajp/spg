//! 9.2.0 — a call no overload takes for its argument count names each
//! argument's type as PostgreSQL 18.6 does. Refused at row time, it named
//! the values' types, and a value does not keep `bit(3)` apart from
//! `bit varying`: `upper('101'::bit(3), 5)` read `function upper(bit
//! varying, integer) does not exist`.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn a_call_of_the_wrong_arity_names_its_arguments_types() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(
        &mut s,
        "create table bt (b bit(4), v varbit, n numeric(5,2), c char(3), d varchar(4))",
    );
    ok(&mut s, "insert into bt values ('1010', '1', 1.5, 'a', 'b')");
    for (sql, signature) in [
        ("select upper('101'::bit(3), 5)", "upper(bit, integer)"),
        (
            "select upper('101'::varbit, 5)",
            "upper(bit varying, integer)",
        ),
        ("select upper(b, n) from bt", "upper(bit, numeric)"),
        (
            "select upper(c, d) from bt",
            "upper(character, character varying)",
        ),
        (
            "select length(1::smallint, 'x'::text)",
            "length(smallint, text)",
        ),
        (
            "select round('a'::text, 1, 2)",
            "round(text, integer, integer)",
        ),
        // an untyped literal beside an argument known only at run time
        ("select upper('x', 1 + 1)", "upper(unknown, integer)"),
    ] {
        assert_eq!(
            err_detail(&mut s, sql).0,
            format!("42883 function {signature} does not exist"),
            "{sql}"
        );
    }
}
