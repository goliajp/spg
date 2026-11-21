//! 9.2.0 — a policy's qualification is printed as PostgreSQL 18.6's deparse
//! prints it: a negative number is a typed constant (`'-1'::integer`), the
//! same under every search_path, and a string constant is cast bare
//! (`'[1]'::vector`). SPG printed `(- 1)` on one path and `(-1)` on the
//! other, and `('[1]')::vector`. Expected values are PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

const NEG: &str = "((a > '-1'::integer) AND (a < '-2147483649'::bigint) AND \
                   ((a)::numeric > '-1.5'::numeric) AND ((- a) < 0))";

#[test]
fn a_policys_negative_constant_is_typed_on_every_path() {
    let mut e = Engine::new();
    for (sql, want) in [
        ("CREATE EXTENSION hstore", ""),
        ("CREATE EXTENSION vector", ""),
        ("CREATE SCHEMA us", ""),
        (
            "CREATE FUNCTION us.uf(x text) RETURNS int LANGUAGE sql IMMUTABLE AS 'SELECT length(x)'",
            "",
        ),
        ("SET search_path = us, public", ""),
        ("CREATE TABLE ut (a int, s text)", ""),
        (
            "CREATE POLICY p1 ON ut USING (a > -1 and a < -2147483649 and a::numeric > -1.5 and -a < 0)",
            "",
        ),
        ("CREATE POLICY up ON ut USING (uf(s) > 0)", ""),
        ("ALTER POLICY up ON ut USING (uf(s) > -1)", ""),
        (
            "SELECT pg_get_expr(polqual, polrelid) FROM pg_policy WHERE polname = 'p1'",
            NEG,
        ),
        ("SELECT qual FROM pg_policies WHERE policyname = 'p1'", NEG),
        (
            "SELECT pg_get_expr(polqual, polrelid) FROM pg_policy WHERE polname = 'up'",
            "(uf(s) > '-1'::integer)",
        ),
        (
            "CREATE TABLE us.ht (c hstore DEFAULT 'c=>d'::hstore || 'e=>f'::hstore)",
            "",
        ),
        (
            "CREATE TABLE us.vt (d int DEFAULT array_length(array['[1]'::vector, '[2]'::halfvec::vector], 1))",
            "",
        ),
        (
            "SELECT pg_get_expr(adbin, adrelid) FROM pg_attrdef WHERE adrelid = 'us.vt'::regclass",
            "array_length(ARRAY['[1]'::vector, ('[2]'::halfvec)::vector], 1)",
        ),
        ("SET search_path = ''", ""),
        (
            "SELECT pg_get_expr(polqual, polrelid) FROM pg_catalog.pg_policy WHERE polname = 'p1'",
            NEG,
        ),
        (
            "SELECT pg_get_expr(polqual, polrelid) FROM pg_catalog.pg_policy WHERE polname = 'up'",
            "(us.uf(s) > '-1'::integer)",
        ),
        (
            "SELECT pg_get_expr(adbin, adrelid) FROM pg_catalog.pg_attrdef WHERE adrelid = 'us.ht'::regclass",
            r#"('"c"=>"d"'::public.hstore OPERATOR(public.||) '"e"=>"f"'::public.hstore)"#,
        ),
        (
            "SELECT pg_get_expr(adbin, adrelid) FROM pg_catalog.pg_attrdef WHERE adrelid = 'us.vt'::regclass",
            "array_length(ARRAY['[1]'::public.vector, ('[2]'::public.halfvec)::public.vector], 1)",
        ),
        ("RESET search_path", ""),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
