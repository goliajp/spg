//! 9.2.0 — an oid, which a value holds as a bigint, casts only where
//! PostgreSQL casts an oid, and text cast to json must be JSON. SPG cast
//! `5::oid` to numeric, money or bytea as a bigint, and `'n'::text::json`
//! answered `n`. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_oid_casts_as_an_oid_and_json_is_checked() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE ko (o oid)");
    ok(&mut s, "INSERT INTO ko VALUES (7)");
    for (sql, msg, at) in [
        (
            "SELECT 5::oid::numeric",
            "cannot cast type oid to numeric",
            Some("::numeric"),
        ),
        (
            "SELECT o::money FROM ko",
            "cannot cast type oid to money",
            Some("::"),
        ),
        (
            "SELECT 'n'::text::json",
            "invalid input syntax for type json",
            None,
        ),
        (
            "SELECT 'n'::name::json",
            "invalid input syntax for type json",
            None,
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'M').as_deref(), Some(msg), "{sql}");
        if let Some(at) = at {
            let want = (sql.find(at).unwrap() + 1).to_string();
            assert_eq!(field(&e.body, b'P'), Some(want), "{sql}");
        }
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT o::int8 || '|' || 5::oid::int4 || '|' || '{\"a\":1}'::text::json::text FROM ko"
        ),
        "7|5|{\"a\":1}"
    );
    let _ = child.kill();
}
