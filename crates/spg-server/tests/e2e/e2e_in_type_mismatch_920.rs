//! `x IN (…)` over a list or a subquery of another type is refused as
//! PostgreSQL 18.6 refuses it: 42883 with its hint, and the cursor at the
//! IN (at the NOT of a NOT IN), as the `=` it compares with is not written.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

const HINT: &str = "No operator matches the given name and argument types. You might need to add explicit \
     type casts.";

#[test]
fn an_in_of_another_type_is_refused_at_the_in() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create table ta (s text, n int)",
        "create table tb (d date, m int)",
        "insert into ta values ('2024-01-01', 1)",
        "insert into tb values ('2024-01-01', 1)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, needle) in [
        ("select s from ta a where a.s in (select d from tb)", "in ("),
        (
            "select s from ta a where a.s not in (select d from tb)",
            "not in",
        ),
        (
            "select s from ta where s in ('2024-01-01'::date, '2024-01-02'::date)",
            "in (",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some("42883"), "{sql}");
        assert_eq!(
            field(&e.body, b'M').as_deref(),
            Some("operator does not exist: text = date"),
            "{sql}"
        );
        assert_eq!(field(&e.body, b'H').as_deref(), Some(HINT), "{sql}");
        let at = sql.find(needle).unwrap() + 1;
        assert_eq!(field(&e.body, b'P'), Some(at.to_string()), "{sql}");
    }
}
