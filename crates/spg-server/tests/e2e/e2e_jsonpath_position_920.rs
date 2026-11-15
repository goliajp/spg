//! A jsonpath literal its input refuses is pointed at, as PostgreSQL 18.6
//! points at it: the error states its own SQLSTATE, and SPG drew no caret
//! for such an error. Where the statement repeats the text, the copy read
//! as jsonpath is the one pointed at. Positions are from live PG.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;
use std::net::TcpStream;

/// `CODE message @position` of the error a statement raises.
fn refusal(s: &mut TcpStream, sql: &str) -> String {
    let msgs = query(s, sql);
    let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
    let get = |c| field(&e.body, c).unwrap_or_default();
    format!("{} {} @{}", get(b'C'), get(b'M'), get(b'P'))
}

#[test]
fn a_refused_jsonpath_is_pointed_at() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for (sql, want) in [
        (
            "select '@'::jsonpath",
            "42601 @ is not allowed in root expressions @8",
        ),
        (
            "select jsonb_path_query('{}', '@')",
            "42601 @ is not allowed in root expressions @31",
        ),
        (
            "select '@', '@'::jsonpath",
            "42601 @ is not allowed in root expressions @13",
        ),
        (
            "select 1 where '{}'::jsonb @? 'last'",
            "42601 LAST is allowed only in array subscripts @31",
        ),
    ] {
        assert_eq!(refusal(&mut s, sql), want, "{sql}");
    }
}
