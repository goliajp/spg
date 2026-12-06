//! An operator no type pair resolves is pointed at where it is written,
//! as PostgreSQL 18.6 does: in `conname || ':' || contype` the second `||`
//! fails, and SPG pointed at the first `||` of the statement whatever the
//! operator was. Expected positions are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_refused_operator_is_pointed_at_where_it_is_written() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(
        &mut s,
        "create table cc (conname text, contype \"char\", n int, j jsonb)",
    );
    ok(&mut s, "create view vv as select conname, contype from cc");
    // the statement, and which occurrence of the operator PostgreSQL points at (1-based)
    for (sql, op, nth) in [
        ("select conname || ':' || contype from cc", "||", 2),
        ("select contype || conname from cc", "||", 1),
        ("select conname || ':' || contype || 'x' from cc", "||", 2),
        ("select conname || cc.contype from cc", "||", 1),
        ("select conname || ':' || contype from vv", "||", 2),
        ("select 1 from cc where n = 1 and j = n", "=", 2),
        ("select 1 from cc where j = n or n = 1", "=", 1),
        ("select n + 1 from cc where n < 2 and j < n", "<", 2),
        ("select n from cc order by n, j < n", "<", 1),
        (
            "select n from cc where n in (select n from cc) and j = n",
            "=",
            1,
        ),
    ] {
        let want = sql.match_indices(op).nth(nth - 1).unwrap().0 + 1;
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'P'), Some(want.to_string()), "{sql}");
    }
}

/// A `t.*` naming a table its alias hides is pointed at where the qualified
/// name starts, `public` in `public.u.*`, as PostgreSQL 18.6 does; SPG gave
/// no position.
#[test]
fn a_hidden_tables_star_is_pointed_at_its_name() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "create table u (a int)");
    for sql in ["select u.* from u x", "select public.u.* from u x"] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(
            field(&e.body, b'M').as_deref(),
            Some("invalid reference to FROM-clause entry for table \"u\"")
        );
        assert_eq!(field(&e.body, b'P').as_deref(), Some("8"), "{sql}");
    }
}

#[test]
fn incompatible_oid_comparison_reports_its_position_and_hint() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "create table ja (id int, o oid)");
    ok(&mut s, "create table jb (id int)");
    for sql in [
        "select 1 from ja x join jb y on x.id=y.id where x.o = 1.0",
        "select 1 from ja x where x.id = 1 and x.o = 1.0",
        "select '表' from ja as \"x\" where \"x\".id = 1 and (\"x\".\"o\") = 1.0",
    ] {
        let msgs = query(&mut s, sql);
        let error = &msgs.iter().find(|m| m.ty == b'E').expect(sql).body;
        let at = sql.rfind('=').unwrap();
        let position = (sql[..at].chars().count() + 1).to_string();
        assert_eq!(field(error, b'C').as_deref(), Some("42883"), "{sql}");
        assert_eq!(
            field(error, b'M').as_deref(),
            Some("operator does not exist: oid = numeric"),
            "{sql}"
        );
        assert_eq!(
            field(error, b'P').as_deref(),
            Some(position.as_str()),
            "{sql}"
        );
        assert_eq!(
            field(error, b'H').as_deref(),
            Some(
                "No operator matches the given name and argument types. You might need to add explicit type casts."
            ),
            "{sql}"
        );
    }
}
