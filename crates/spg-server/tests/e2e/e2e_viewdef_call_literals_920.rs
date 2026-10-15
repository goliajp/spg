//! 9.2.0 — a view's constants are laid out as PostgreSQL 18.6 lays them
//! out.
//!
//! A string constant passed to a call was printed as written where
//! PostgreSQL types it as the call's parameter (`upper('x'::text)`,
//! `to_tsquery('english'::regconfig, 'a'::text)`); a text search constant
//! was printed as written where PostgreSQL prints the value it was read
//! as; and beside an operator other than a comparison, a cast constant
//! kept its written form. Expected values are PostgreSQL 18.6's for the
//! same statements.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_view_types_its_constants_as_postgres_does() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE tv (a text, n int, v tsvector)",
        "CREATE VIEW v1 AS SELECT upper('x') AS u, lpad(a, 4, '0') AS l, \
         replace(a, 'x', 'y') AS r, concat(a, 'z') AS c, coalesce(a, 'q') AS co, \
         length('abc') AS le, split_part(a, ',', 2) AS sp, \
         to_tsquery('english', 'a') AS tq, md5('x') AS m, power(2, 3) AS pw FROM tv",
        "CREATE VIEW v2 AS SELECT 'hello'::tsquery AS q, 'a & b'::tsquery AS q2, \
         'b a'::tsvector AS tv, v @@ 'x | y'::tsquery AS mt, n + 1 AS np FROM tv",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(&mut s, "SELECT pg_get_viewdef('v1'::regclass)"),
        " SELECT upper('x'::text) AS u,\n    lpad(a, 4, '0'::text) AS l,\n    \
         replace(a, 'x'::text, 'y'::text) AS r,\n    concat(a, 'z') AS c,\n    \
         COALESCE(a, 'q'::text) AS co,\n    length('abc'::text) AS le,\n    \
         split_part(a, ','::text, 2) AS sp,\n    \
         to_tsquery('english'::regconfig, 'a'::text) AS tq,\n    \
         md5('x'::text) AS m,\n    \
         power((2)::double precision, (3)::double precision) AS pw\n   FROM tv;"
    );
    assert_eq!(
        one(&mut s, "SELECT pg_get_viewdef('v2'::regclass)"),
        " SELECT '''hello'''::tsquery AS q,\n    '''a'' & ''b'''::tsquery AS q2,\n    \
         '''a'' ''b'''::tsvector AS tv,\n    (v @@ '''x'' | ''y'''::tsquery) AS mt,\n    \
         (n + 1) AS np\n   FROM tv;"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
