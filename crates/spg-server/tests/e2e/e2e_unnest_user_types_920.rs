//! 9.2.0 — `unnest` of a column holding an array of a user type (an enum,
//! a domain, a range type or its multirange) in the select list gives
//! elements of that type, as PostgreSQL 18.6 names and orders them. SPG
//! answered the type they are stored as. Expected values are PostgreSQL
//! 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn an_unnested_user_type_array_gives_its_elements_type() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            ("create type ee as enum ('a','b')", ""),
            ("create domain dd as int check (value > 0)", ""),
            ("create type floatrange as range (subtype = float8)", ""),
            (
                "create table et (x ee[], d dd[], r floatrange[], m floatmultirange[])",
                "",
            ),
            (
                "insert into et values ('{a,b}', '{1,2}', '{\"[1,2)\"}', '{\"{[1,2)}\"}')",
                "",
            ),
            (
                "select unnest(x), pg_typeof(unnest(x)) from et",
                "a|ee\nb|ee",
            ),
            (
                "select pg_typeof(unnest(d)), pg_typeof(unnest(r)), pg_typeof(unnest(m)) from et",
                "dd|floatrange|floatmultirange\ndd|floatrange|floatmultirange",
            ),
            ("select unnest(x) < 'b' from et", "t\nf"),
        ],
    );
}
