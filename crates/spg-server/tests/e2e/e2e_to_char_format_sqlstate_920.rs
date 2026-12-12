//! 9.2.0 — a number picture `to_char` cannot use is refused under
//! PostgreSQL's SQLSTATE, with its DETAIL apart from the message: 42601 for
//! a malformed picture, 22P02 for an ordinal with no digit before it. SPG
//! answered 42883 for all of them, the DETAIL inside the message.
//! Expected answers are PostgreSQL 18.6's.

use crate::common::ChildGuard;
use crate::e2e_error_position_900::{field, open, query};
use crate::e2e_table_locks_920::{spawn, unique_dir};

#[test]
fn a_refused_number_picture_has_postgresqls_sqlstate() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _child = ChildGuard(child);
    let mut s = open(&addr);
    let incompatible = "\"EEEE\" may only be used together with digit and decimal point patterns.";
    for (sql, code, message, detail) in [
        (
            "SELECT to_char(1, 'TH')",
            "22P02",
            "\".\" is not a number",
            "",
        ),
        (
            "SELECT to_char(1, 'SS')",
            "42601",
            "cannot use \"S\" twice",
            "",
        ),
        (
            "SELECT to_char(1234, 'FM9.99EEEE')",
            "42601",
            "\"EEEE\" is incompatible with other formats",
            incompatible,
        ),
        (
            "SELECT to_char(1, '9EEEE9')",
            "42601",
            "\"EEEE\" must be the last pattern used",
            "",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(
            (*b"CMD").map(|c| field(&e.body, c).unwrap_or_default()),
            [code, message, detail].map(String::from),
            "{sql}"
        );
    }
}
