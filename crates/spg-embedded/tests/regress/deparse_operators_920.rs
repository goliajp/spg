//! 9.2.0 — the operators the parser keeps as calls, printed back as
//! PostgreSQL 18.6's deparse prints them, which pg_dump copies:
//! `(x ^ (2)::double precision)`, `(s ~* 'a'::text)`, `(s ^@ 'a'::text)`.
//! SPG printed the calls they lower onto, `power(x, 2)` and
//! `regexp_like(s, 'a', 'i')`, and an index on one with one pair of
//! parentheses where PostgreSQL has two.

use spg_embedded::Database;
use spg_storage::Value;

fn first(db: &mut Database, sql: &str) -> Value<'static> {
    db.query(sql).unwrap().remove(0).remove(0)
}

#[test]
fn a_lowered_operator_prints_as_the_operator() {
    let mut db = Database::open_in_memory();
    db.execute("create table op (x float8, s text, n numeric, i int, r real, v varchar(5))")
        .unwrap();
    db.execute("create view vop as select x ^ 2 as a, n ^ 2 as b, i ^ 2 as c, s ~ 'a' as d, s ~* 'a' as e, s !~ 'a' as f, s !~* 'a' as g, s ^@ 'a' as h, 2 ^ 3 as k, -x ^ 2 as m, n ^ 1.5 as o, r ^ 2 as p, i ^ n as q, (x ^ 2) > 1 as u from op").unwrap();
    db.execute("CREATE INDEX op_i ON op ((x ^ 2))").unwrap();
    db.execute("ALTER TABLE op ADD CONSTRAINT ck CHECK (s ~ '^a' AND x ^ 2 > 1 AND s !~* 'z')")
        .unwrap();
    assert_eq!(
        first(&mut db, "SELECT pg_get_viewdef('vop')"),
        Value::text(
            " SELECT (x ^ (2)::double precision) AS a,\n    (n ^ (2)::numeric) AS b,\n    ((i)::double precision ^ (2)::double precision) AS c,\n    (s ~ 'a'::text) AS d,\n    (s ~* 'a'::text) AS e,\n    (s !~ 'a'::text) AS f,\n    (s !~* 'a'::text) AS g,\n    (s ^@ 'a'::text) AS h,\n    ((2)::double precision ^ (3)::double precision) AS k,\n    ((- x) ^ (2)::double precision) AS m,\n    (n ^ 1.5) AS o,\n    ((r)::double precision ^ (2)::double precision) AS p,\n    ((i)::numeric ^ n) AS q,\n    ((x ^ (2)::double precision) > (1)::double precision) AS u\n   FROM op;"
        )
    );
    assert_eq!(
        first(&mut db, "SELECT pg_get_viewdef('vop', true)"),
        Value::text(
            " SELECT x ^ 2::double precision AS a,\n    n ^ 2::numeric AS b,\n    i::double precision ^ 2::double precision AS c,\n    s ~ 'a'::text AS d,\n    s ~* 'a'::text AS e,\n    s !~ 'a'::text AS f,\n    s !~* 'a'::text AS g,\n    s ^@ 'a'::text AS h,\n    2::double precision ^ 3::double precision AS k,\n    (- x) ^ 2::double precision AS m,\n    n ^ 1.5 AS o,\n    r::double precision ^ 2::double precision AS p,\n    i::numeric ^ n AS q,\n    (x ^ 2::double precision) > 1::double precision AS u\n   FROM op;"
        )
    );
    assert_eq!(
        first(
            &mut db,
            "SELECT indexdef FROM pg_indexes WHERE tablename = 'op'"
        ),
        Value::text("CREATE INDEX op_i ON public.op USING btree (((x ^ (2)::double precision)))")
    );
    let ck = "FROM pg_constraint WHERE conname = 'ck'";
    assert_eq!(
        first(&mut db, &format!("SELECT pg_get_constraintdef(oid) {ck}")),
        Value::text(
            "CHECK (((s ~ '^a'::text) AND ((x ^ (2)::double precision) > (1)::double precision) AND (s !~* 'z'::text)))"
        )
    );
    assert_eq!(
        first(
            &mut db,
            &format!("SELECT pg_get_constraintdef(oid, true) {ck}")
        ),
        Value::text(
            "CHECK (s ~ '^a'::text AND (x ^ 2::double precision) > 1::double precision AND s !~* 'z'::text)"
        )
    );
    // the view read back from its stored text still computes the operators
    db.execute("INSERT INTO op VALUES (2, 'abc', 3, 2, 2, 'x')")
        .unwrap();
    assert_eq!(
        first(
            &mut db,
            "SELECT concat_ws('|', a, b, c, d, e, f, g, h, k, m, o, p, q, u) FROM vop"
        ),
        Value::text(
            "4|9.0000000000000000|4|t|t|f|f|t|8|4|5.1961524227066319|4|8.0000000000000000|t"
        )
    );
}
