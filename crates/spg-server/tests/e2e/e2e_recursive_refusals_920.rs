//! 9.2.0 — a recursive WITH query's shape is refused as PostgreSQL 18.6
//! refuses it: 42P19 for an aggregate in its recursive term or a reference
//! to itself in the wrong place, 0A000 for ORDER BY, LIMIT or OFFSET in
//! it, each at the token it is about. SPG answered 42601 at the end of the
//! WITH query, said LIMIT for OFFSET, and ran `having count(*) > 0` in the
//! recursive term until its iteration limit.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_recursive_query_s_shape_is_refused_at_the_token() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create table t(k int)");
    for (sql, code, msg, at) in [
        (
            "with recursive r(n) as (select 1 union all select max(n)+1 from r where n<3) select count(*) from r",
            "42P19",
            "aggregate functions are not allowed in a recursive query's recursive term",
            "51",
        ),
        (
            "with recursive r(n) as (select 1 union all select n+1 from r group by n having count(*) > 0) select count(*) from r",
            "42P19",
            "aggregate functions are not allowed in a recursive query's recursive term",
            "80",
        ),
        (
            "with recursive r(n) as (select 1 union all select n+1 from t left join r on true) select count(*) from r",
            "42P19",
            "recursive reference to query \"r\" must not appear within an outer join",
            "72",
        ),
        (
            "with recursive r(n) as (select 1 union all select n+1 from r where n in (select n from r)) select count(*) from r",
            "42P19",
            "recursive reference to query \"r\" must not appear within a subquery",
            "88",
        ),
        (
            "with recursive r(n) as (select 1 union all select (select max(n) from r)+1 from r where n<3) select count(*) from r",
            "42P19",
            "recursive reference to query \"r\" must not appear within a subquery",
            "71",
        ),
        (
            "with recursive r(n) as (select 1 union all select n+1 from r where n<3 order by 1) select count(*) from r",
            "0A000",
            "ORDER BY in a recursive query is not implemented",
            "81",
        ),
        (
            "with recursive r(n) as (select 1 union all select n+1 from r where n<3 limit 1) select count(*) from r",
            "0A000",
            "LIMIT in a recursive query is not implemented",
            "78",
        ),
        (
            "with recursive a(n) as (select 1 union all select 2), r(n) as (select 1 union all select sum(n)::int from r) select count(*) from r",
            "42P19",
            "aggregate functions are not allowed in a recursive query's recursive term",
            "90",
        ),
        (
            "with recursive r(n) as (select 1 union all select n+1 from r, r r2 where r.n<3) select count(*) from r",
            "42P19",
            "recursive reference to query \"r\" must not appear more than once",
            "63",
        ),
        (
            "with recursive r(n) as (select n from r union all select 1) select count(*) from r",
            "42P19",
            "recursive reference to query \"r\" must not appear within its non-recursive term",
            "39",
        ),
        (
            "with recursive r(n) as (select 1 union all select (max(n))+1 from r) select count(*) from r",
            "42P19",
            "aggregate functions are not allowed in a recursive query's recursive term",
            "52",
        ),
        (
            "with recursive r(n) as (select 1 union all select n+1 from r where n<3 offset 1) select count(*) from r",
            "0A000",
            "OFFSET in a recursive query is not implemented",
            "79",
        ),
        (
            "with recursive r(n) as (select 1 union all select n+1 from r right join t on true) select count(*) from r",
            "42P19",
            "recursive reference to query \"r\" must not appear within an outer join",
            "60",
        ),
        (
            "with recursive r(n) as (select 1 union all select n+1 from t full join r on true) select count(*) from r",
            "42P19",
            "recursive reference to query \"r\" must not appear within an outer join",
            "72",
        ),
        (
            "with recursive r(n) as (select 1 union all select n+1 from r full join t on true) select count(*) from r",
            "42P19",
            "recursive reference to query \"r\" must not appear within an outer join",
            "60",
        ),
    ] {
        let (c, m, p) = refused(&mut s, sql);
        assert_eq!((c.as_str(), m.as_str()), (code, msg), "{sql}");
        assert_eq!(p.as_deref(), Some(at), "{sql}");
    }
}
