//! 9.2.0 — a minus over a number literal prints as the negative constant
//! PostgreSQL 18.6's parser folds it into, `'-1'::integer`, in a view, a
//! CHECK and an index alike; SPG printed `(- 1)`. Beside a numeric or float
//! operand it carries the coercion, `('-1'::integer)::numeric`, and a
//! number argument keeps its own type where an overload takes it: `abs(3)`,
//! where SPG printed `abs((3)::double precision)`.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_negative_constant_prints_as_postgresql_folds_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "create table j (n int, x numeric, f float8, b bigint, check (n > -1), check (x > -1.5))",
        "create view v1 as select -1 as a, -1.5 as b, -n as c, - (1) as d, \
         -2147483648 as e, -9999999999 as g from j",
        "create index on j ((n + -1))",
        "create table m (x numeric, f float8, check (x > -1), check (f < -2), \
         check (x in (-1, 2)))",
        "create view v2 as select -1 + n as a, abs(-3) as b, abs(3) as c, round(-2.5) as d from j",
        "create view v4 as select abs(9999999999) as a, abs(-9999999999) as b from j",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(&mut s, "select pg_get_viewdef('v1')"),
        [
            " SELECT '-1'::integer AS a,\n    '-1.5'::numeric AS b,\n    (- n) AS c,\n    \
          '-1'::integer AS d,\n    '-2147483648'::integer AS e,\n    \
          '-9999999999'::bigint AS g\n   FROM j;"
        ]
    );
    assert_eq!(
        ok(
            &mut s,
            "select pg_get_constraintdef(oid) from pg_constraint \
             where conrelid = 'j'::regclass order by conname"
        ),
        [
            "CHECK ((n > '-1'::integer))",
            "CHECK ((x > '-1.5'::numeric))"
        ]
    );
    assert_eq!(
        ok(
            &mut s,
            "select indexdef from pg_indexes where tablename = 'j'"
        ),
        ["CREATE INDEX j_expr_idx ON public.j USING btree (((n + '-1'::integer)))"]
    );
    assert_eq!(
        ok(
            &mut s,
            "select pg_get_constraintdef(oid) from pg_constraint \
             where conrelid = 'm'::regclass order by conname"
        ),
        [
            "CHECK ((f < ('-2'::integer)::double precision))",
            "CHECK ((x > ('-1'::integer)::numeric))",
            "CHECK ((x = ANY (ARRAY[('-1'::integer)::numeric, (2)::numeric])))"
        ]
    );
    assert_eq!(
        ok(&mut s, "select pg_get_viewdef('v2')"),
        [
            " SELECT ('-1'::integer + n) AS a,\n    abs('-3'::integer) AS b,\n    \
          abs(3) AS c,\n    round('-2.5'::numeric) AS d\n   FROM j;"
        ]
    );
    assert_eq!(
        ok(&mut s, "select pg_get_viewdef('v4')"),
        [
            " SELECT abs('9999999999'::bigint) AS a,\n    abs('-9999999999'::bigint) AS b\n   FROM j;"
        ]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
