//! 9.2.0 — an index key that calls a schema-qualified function that does
//! not exist is refused with the caret under its name, as PostgreSQL 18.6
//! draws it, and so is a later key part: SPG drew no caret for a bare
//! `public.lower(s)` key, and built the index when that call was the
//! second key part, which it never looked at.

use crate::common;
use crate::e2e_pg_extended::{local_spawn, open, read_until_ready, send_query, unique_tmpdir};
use crate::e2e_zone_name_position_920::error;

#[test]
fn a_qualified_call_in_an_index_key_is_refused_under_its_name() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    send_query(&mut s, "create table t (id int, s text)");
    read_until_ready(&mut s);
    for (sql, missing) in [
        (
            "create index i9 on t (public.lower(s))",
            "public.lower(text)",
        ),
        (
            "create index i12 on t (public.nosuch(s))",
            "public.nosuch(text)",
        ),
        (
            "create index i13 on t ((public.lower(s)))",
            "public.lower(text)",
        ),
        (
            "create index i15 on t (lower(s), public.lower(s))",
            "public.lower(text)",
        ),
    ] {
        let at = sql.rfind("public.").unwrap() + 1;
        assert_eq!(
            error(&mut s, sql),
            (format!("function {missing} does not exist"), Some(at)),
            "{sql}"
        );
    }
}
