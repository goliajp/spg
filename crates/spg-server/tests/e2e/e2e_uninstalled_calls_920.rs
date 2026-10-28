//! 9.2.0 — a call to a function an extension supplies, made while the
//! extension is not installed, is refused naming its argument types as
//! PostgreSQL 18.6 resolves them: a literal not yet typed is `unknown`,
//! where SPG wrote `text`, and an expression is typed without running it,
//! where SPG ran `akeys(1 / 0)` and answered `division by zero`.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, unique_dir};

#[test]
fn an_uninstalled_extensions_call_names_its_argument_types() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    for (sql, want) in [
        (
            "select * from populate_record(null::record, 'a=>1')",
            "42883 function populate_record(record, unknown) does not exist",
        ),
        (
            "select populate_record(null::record, 'a=>1')",
            "42883 function populate_record(record, unknown) does not exist",
        ),
        (
            "select akeys(1 / 0)",
            "42883 function akeys(integer) does not exist",
        ),
        (
            "select akeys(null)",
            "42883 function akeys(unknown) does not exist",
        ),
        // a literal's input runs while the call is resolved
        (
            "select populate_record(null::record, 'x'::int)",
            "22P02 invalid input syntax for type integer: \"x\"",
        ),
    ] {
        assert_eq!(err_detail(&mut s, sql).0, want, "{sql}");
    }
}
