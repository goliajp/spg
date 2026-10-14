//! 9.2.0 — a cast in a view as PostgreSQL 18.6's deparse writes it: the
//! type by its canonical name (`double precision`, `character
//! varying(3)`, `timestamp without time zone`), a cast that changes
//! nothing left out (`x::int` of an int column, `now()::timestamptz`), and
//! a cast constant as the analysis leaves it (`true`, `7`, `1.5`). SPG
//! wrote every cast as it was typed.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_cast_in_a_view_is_written_as_pg_writes_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (x int, y text)",
        "CREATE VIEW g1 AS SELECT x::int4 AS a, x::int8 AS b, x::float8 AS d, x::bool AS f, y::varchar(3) AS g, y::char AS j, x::decimal(5,2) AS k, now()::timestamptz AS m, now()::timestamp AS n, now()::timetz AS o FROM t",
        "CREATE VIEW g2 AS SELECT '1'::int8 AS a, 'x'::varchar(3) AS b, '1'::float8 AS c, 't'::bool AS d, '7'::int AS e, 'x'::char(2) AS f, '1.5'::decimal AS g, '2020-01-02 03:04:05'::timestamp AS h",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT pg_get_viewdef('g1'::regclass)",
            " SELECT x AS a,\n    (x)::bigint AS b,\n    (x)::double precision AS d,\n    (x)::boolean AS f,\n    (y)::character varying(3) AS g,\n    (y)::character(1) AS j,\n    (x)::numeric(5,2) AS k,\n    now() AS m,\n    (now())::timestamp without time zone AS n,\n    (now())::time with time zone AS o\n   FROM t;",
        ),
        (
            "SELECT pg_get_viewdef('g1'::regclass, true)",
            " SELECT x AS a,\n    x::bigint AS b,\n    x::double precision AS d,\n    x::boolean AS f,\n    y::character varying(3) AS g,\n    y::character(1) AS j,\n    x::numeric(5,2) AS k,\n    now() AS m,\n    now()::timestamp without time zone AS n,\n    now()::time with time zone AS o\n   FROM t;",
        ),
        (
            "SELECT pg_get_viewdef('g2'::regclass)",
            " SELECT '1'::bigint AS a,\n    'x'::character varying(3) AS b,\n    '1'::double precision AS c,\n    true AS d,\n    7 AS e,\n    'x'::character(2) AS f,\n    1.5 AS g,\n    '2020-01-02 03:04:05'::timestamp without time zone AS h;",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
