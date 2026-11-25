//! 9.2.0 — a call of no function is refused before any row is read wherever
//! it is written: under IS NULL, in a CASE, in an IN list or a BETWEEN, as
//! PostgreSQL 18.6 refuses it while analysing the statement. Over an empty
//! table SPG answered no rows. Expected values are PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_call_of_no_function_is_refused_wherever_it_is_written() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create table t (a int)", ""),
            (
                "select nosuch(1) is null from t",
                "ERROR:  42883: function nosuch(integer) does not exist",
            ),
            (
                "select 1 from t where nosuch(a) is not null",
                "ERROR:  42883: function nosuch(integer) does not exist",
            ),
            (
                "select case when nosuch(1) = 1 then 1 end from t",
                "ERROR:  42883: function nosuch(integer) does not exist",
            ),
            (
                "select 1 from t where a in (nosuch(1))",
                "ERROR:  42883: function nosuch(integer) does not exist",
            ),
            (
                "select 1 from t where nosuch(a) between 1 and 2",
                "ERROR:  42883: function nosuch(integer) does not exist",
            ),
            ("select count(*) from t where a in (values (1))", "0"),
        ],
    );
}
