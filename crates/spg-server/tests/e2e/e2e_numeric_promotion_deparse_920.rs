//! 9.2.0 — where an operator joins numbers of two categories, the
//! definition shows the cast PostgreSQL 18.6 puts on the lower side: an
//! integer meeting a numeric is cast to numeric, anything meeting a float
//! to double precision (`m * (2)::numeric`, `(id)::numeric + 1.5`), in an
//! index's definition, a view's in both forms, and a duplicate key's
//! DETAIL. SPG printed the bare operands, which restore to the same
//! expression but read differently from what pg_dump of PostgreSQL shows.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn a_promoted_operand_shows_its_cast() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create table t (id int, m numeric, f float8, r real, b bigint)",
        "create index i1 on t ((m * 2))",
        "create index i6 on t ((r * 2))",
        "create index i7 on t ((id + 1.5))",
        "create index j2 on t ((f * r))",
        "create view v2 as select id > 1.5 as a, m * -1 as b, f > m as d, \
         (id + b) * 1.5 as g, id / 2 as i from t",
        "create table d (m numeric)",
        "insert into d values (1.5), (1.50)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(
            &mut s,
            "select indexdef from pg_indexes where tablename = 't' order by 1"
        ),
        [
            "CREATE INDEX i1 ON public.t USING btree (((m * (2)::numeric)))",
            "CREATE INDEX i6 ON public.t USING btree (((r * (2)::double precision)))",
            "CREATE INDEX i7 ON public.t USING btree ((((id)::numeric + 1.5)))",
            "CREATE INDEX j2 ON public.t USING btree (((f * r)))",
        ]
    );
    assert_eq!(
        ok(&mut s, "select pg_get_viewdef('v2')"),
        [
            " SELECT ((id)::numeric > 1.5) AS a,\n    (m * ('-1'::integer)::numeric) AS b,\n    \
          (f > (m)::double precision) AS d,\n    (((id + b))::numeric * 1.5) AS g,\n    \
          (id / 2) AS i\n   FROM t;"
        ]
    );
    assert_eq!(
        ok(&mut s, "select pg_get_viewdef('v2', true)"),
        [
            " SELECT id::numeric > 1.5 AS a,\n    m * '-1'::integer::numeric AS b,\n    \
          f > m::double precision AS d,\n    (id + b)::numeric * 1.5 AS g,\n    \
          id / 2 AS i\n   FROM t;"
        ]
    );
    assert_eq!(
        err_detail(&mut s, "create unique index ud on d ((m * 2))").1,
        "Key ((m * 2::numeric))=(3.0) is duplicated."
    );
}
