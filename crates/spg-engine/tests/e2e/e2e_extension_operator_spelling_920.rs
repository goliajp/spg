//! 9.2.0 — `OPERATOR(public.<->)` and the other operators an extension
//! brings, written with the extension's schema. pg_dump writes a view's use
//! of them that way under its empty search path, and each was refused with
//! `operator does not exist: vector public.<-> vector`, so such a dump from
//! PostgreSQL did not restore. Expected values are PostgreSQL 18.4 with
//! pgvector 0.8.2 and hstore 1.8.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn an_extension_operator_is_reached_through_its_schema() {
    let mut e = Engine::new();
    for (sql, want) in [
        ("CREATE EXTENSION vector", ""),
        ("CREATE EXTENSION hstore", ""),
        // operands named as the operator's stand-ins are left as they are
        ("CREATE TABLE qr (r hstore, l text)", ""),
        ("INSERT INTO qr VALUES ('a=>1, b=>2', 'b')", ""),
        ("SET search_path = ''", ""),
        (
            "SELECT '[1,1]'::public.vector OPERATOR(public.<->) '[0,0]'::public.vector, \
             '[1,2]'::public.vector OPERATOR(public.<+>) '[0,0]'::public.vector, \
             '[1]'::public.vector OPERATOR(public.+) '[2]'::public.vector",
            "1.4142135623730951|3|[3]",
        ),
        (
            "SELECT public.hstore('a'::text, 'b'::text) OPERATOR(public.||) '\"c\"=>\"d\"'::public.hstore",
            r#""a"=>"b", "c"=>"d""#,
        ),
        (
            "SELECT r OPERATOR(public.->) l, r OPERATOR(public.?) 'a', \
             r OPERATOR(public.@>) 'a=>1'::public.hstore FROM public.qr",
            "2|t|t",
        ),
        // in what an UPDATE writes, and in a value no statement plans first
        ("UPDATE public.qr SET l = r OPERATOR(public.->) 'a'", ""),
        ("SELECT l FROM public.qr", "1"),
        ("CREATE TABLE public.qn (d float8)", ""),
        (
            "INSERT INTO public.qn VALUES ('[3,4]'::public.vector OPERATOR(public.<->) '[0,0]'::public.vector)",
            "",
        ),
        ("SELECT d FROM public.qn", "5"),
        // nor are they hidden by a user operator of the name over other types
        (
            "CREATE FUNCTION public.ii(int, int) RETURNS int LANGUAGE sql AS 'SELECT $1 * 10 + $2'",
            "",
        ),
        (
            "CREATE OPERATOR public.-> (LEFTARG = int, RIGHTARG = int, FUNCTION = public.ii)",
            "",
        ),
        (
            "SELECT r OPERATOR(public.->) l, 1 OPERATOR(public.->) 2 FROM public.qr",
            "|12",
        ),
        // the built-in operator is no extension's
        (
            "SELECT 1 OPERATOR(public.+) 2",
            "ERROR:  42883: operator does not exist: integer public.+ integer\n\
             HINT:  No operator matches the given name and argument types. You might need to add explicit type casts.",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
