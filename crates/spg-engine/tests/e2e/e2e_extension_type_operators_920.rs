//! 9.2.0 — `CREATE OPERATOR` takes an extension's type as an operand
//! (`leftarg = hstore`, `public.vector`), and the operator answers where
//! its operand types reach it: `r -> 7` is the user's `->` over hstore and
//! integer, while `r -> 'a'` is still hstore's own, an untyped constant
//! beside an hstore reading as hstore's operator does, as PostgreSQL 18.6
//! resolves both, and a view using it holds the operator off DROP OPERATOR.
//! SPG refused the operand type (`type "hstore" does not
//! exist`) and answered `r -> 7` as a JSON path. Expected values are
//! PostgreSQL's with pgvector and hstore.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn an_operator_may_take_an_extensions_type() {
    let mut e = Engine::new();
    for (sql, want) in [
        ("CREATE EXTENSION hstore", ""),
        ("CREATE EXTENSION vector", ""),
        (
            "CREATE FUNCTION hget(h hstore, n int) RETURNS text LANGUAGE sql IMMUTABLE AS 'select (h -> n::text)'",
            "",
        ),
        (
            "CREATE OPERATOR -> (leftarg = hstore, rightarg = integer, function = hget)",
            "",
        ),
        ("CREATE TABLE r6 (r hstore)", ""),
        ("INSERT INTO r6 VALUES ('7=>x, a=>b')", ""),
        (
            "SELECT r -> 7, r -> 'a', r OPERATOR(public.->) 7 FROM r6",
            "x|b|x",
        ),
        (
            "CREATE FUNCTION vsum(a vector, b vector) RETURNS float8 LANGUAGE sql IMMUTABLE AS 'select (a <#> b) * -1'",
            "",
        ),
        (
            "CREATE OPERATOR <<>> (leftarg = public.vector, rightarg = vector, function = vsum, commutator = <<>>)",
            "",
        ),
        ("SELECT '[1,2]'::vector <<>> '[3,4]'::vector", "11"),
        (
            "SELECT string_agg(concat_ws('|', oprname, oprleft::regtype, oprright::regtype, oprresult::regtype), ';' ORDER BY oprname) FROM pg_operator WHERE oprcode::text IN ('hget', 'vsum')",
            "->|hstore|integer|text;<<>>|vector|vector|double precision",
        ),
        ("CREATE VIEW r6v AS SELECT r -> 7 x, r -> 'a' y FROM r6", ""),
        (
            "SELECT pg_get_viewdef('r6v')",
            " SELECT (r -> 7) AS x,
    (r -> 'a'::text) AS y
   FROM r6;",
        ),
        // the view holds off the operator it uses, by its built-in spelling too
        (
            "DROP OPERATOR -> (hstore, integer)",
            "ERROR:  2BP01: cannot drop operator ->(hstore,integer) because other objects depend on it
DETAIL:  view r6v depends on operator ->(hstore,integer)
HINT:  Use DROP ... CASCADE to drop the dependent objects too.",
        ),
        ("SET search_path = ''", ""),
        (
            "SELECT pg_catalog.pg_get_viewdef('public.r6v')",
            " SELECT (r OPERATOR(public.->) 7) AS x,
    (r OPERATOR(public.->) 'a'::text) AS y
   FROM public.r6;",
        ),
        ("RESET search_path", ""),
        ("DROP VIEW r6v", ""),
        ("DROP OPERATOR -> (hstore, integer)", ""),
        ("SELECT r -> 'a' FROM r6", "b"),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
