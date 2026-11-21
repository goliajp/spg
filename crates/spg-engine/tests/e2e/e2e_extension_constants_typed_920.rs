//! 9.2.0 — the constants and casts of an expression over an extension's
//! objects are written as PostgreSQL 18.6 writes them, under either path:
//! an untyped argument of an extension function as the overload it reaches
//! takes it (`hstore('a'::text, 'b'::text)`), a constant beside an
//! extension operator as that operator reads it (`h -> 'k'::text`) also in
//! a stored default or generated column, `ARRAY[]::vector[]` bare, and an
//! integer compared with a qualified `OPERATOR(public.<->)` as double
//! precision. Expected values are PostgreSQL's with pgvector and hstore.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

const DEFAULTS: &str = "SELECT string_agg(pg_get_expr(adbin, adrelid), E'\\n' ORDER BY adnum) FROM pg_catalog.pg_attrdef WHERE adrelid = 'public.c8'::regclass";
const CHECKS: &str = "SELECT string_agg(pg_get_constraintdef(oid), E'\\n' ORDER BY conname) FROM pg_catalog.pg_constraint WHERE conrelid = 'public.c8'::regclass";
const POLICY: &str =
    "SELECT pg_get_expr(polqual, polrelid) FROM pg_catalog.pg_policy WHERE polname = 'pc'";
const VIEW: &str = "SELECT pg_catalog.pg_get_viewdef('public.c8v')";

#[test]
fn an_extension_expression_types_its_constants() {
    let mut e = Engine::new();
    for (sql, want) in [
        ("CREATE EXTENSION vector", ""),
        ("CREATE EXTENSION hstore", ""),
        (
            "CREATE TABLE c8 (id int, h hstore default hstore('a', 'b'), v vector(2) default '[0,0]', w vector(2), g text generated always as (h -> 'k') stored, e vector[] default array[]::vector[], check (v <-> w < 5), check (h ? 'a'))",
            "",
        ),
        (
            "CREATE POLICY pc ON c8 USING (h ? 'a' and v <-> '[1,1]' < 3)",
            "",
        ),
        (
            "CREATE VIEW c8v AS SELECT hstore('x', 'y') hx, h || 'c=>d' hc, h ?| array['a'] q, v <-> '[1,1]' d FROM c8",
            "",
        ),
        (
            DEFAULTS,
            r#"hstore('a'::text, 'b'::text)
'[0,0]'::vector
(h -> 'k'::text)
ARRAY[]::vector[]"#,
        ),
        (
            CHECKS,
            r#"CHECK (((v <-> w) < (5)::double precision))
CHECK ((h ? 'a'::text))"#,
        ),
        (
            POLICY,
            r#"((h ? 'a'::text) AND ((v <-> '[1,1]'::vector) < (3)::double precision))"#,
        ),
        (
            VIEW,
            r#" SELECT hstore('x'::text, 'y'::text) AS hx,
    (h || '"c"=>"d"'::hstore) AS hc,
    (h ?| ARRAY['a'::text]) AS q,
    (v <-> '[1,1]'::vector) AS d
   FROM c8;"#,
        ),
        ("SET search_path = ''", ""),
        (
            DEFAULTS,
            r#"public.hstore('a'::text, 'b'::text)
'[0,0]'::public.vector
(h OPERATOR(public.->) 'k'::text)
ARRAY[]::public.vector[]"#,
        ),
        (
            CHECKS,
            r#"CHECK (((v OPERATOR(public.<->) w) < (5)::double precision))
CHECK ((h OPERATOR(public.?) 'a'::text))"#,
        ),
        (
            POLICY,
            r#"((h OPERATOR(public.?) 'a'::text) AND ((v OPERATOR(public.<->) '[1,1]'::public.vector) < (3)::double precision))"#,
        ),
        (
            VIEW,
            r#" SELECT public.hstore('x'::text, 'y'::text) AS hx,
    (h OPERATOR(public.||) '"c"=>"d"'::public.hstore) AS hc,
    (h OPERATOR(public.?|) ARRAY['a'::text]) AS q,
    (v OPERATOR(public.<->) '[1,1]'::public.vector) AS d
   FROM public.c8;"#,
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
