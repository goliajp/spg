//! 9.2.0 — a function's user types under any search path, as on
//! PostgreSQL 18.6. With `public` off the path, as in a dump, a function
//! taking or returning `public.mood` is made, called and named by the
//! type it declares: `format_type`, `pg_get_function_arguments` and
//! `regprocedure` qualify it, the call answers the value instead of an
//! empty string, and `CREATE CAST` finds it. A SQL body may read a parameter of another schema's
//! type, and `'f(mood)'::regprocedure` finds a function by a user type.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_signature_keeps_its_types_off_the_search_path() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE SCHEMA s2");
    ok(&mut s, "CREATE TYPE s2.color AS ENUM ('red')");
    // a parameter of another schema's type, read by the body
    ok(
        &mut s,
        "CREATE FUNCTION s2.pick(c s2.color) RETURNS s2.color LANGUAGE sql AS $$ SELECT c $$",
    );
    assert_eq!(one(&mut s, "SELECT s2.pick('red')"), "red");
    // a dump's own spelling, with nothing on the path
    ok(
        &mut s,
        "SELECT pg_catalog.set_config('search_path', '', false)",
    );
    ok(&mut s, "CREATE TYPE public.mood AS ENUM ('ok', 'bad')");
    ok(
        &mut s,
        "CREATE FUNCTION public.mood_id(m public.mood, c s2.color, ms public.mood[]) \
         RETURNS public.mood LANGUAGE sql AS $_$ SELECT m $_$",
    );
    assert_eq!(
        one(&mut s, "SELECT public.mood_id('ok', 'red', '{bad}')"),
        "ok"
    );
    assert_eq!(
        ok(
            &mut s,
            "SELECT pg_catalog.format_type(t, NULL) FROM (SELECT pg_catalog.unnest(proargtypes) t \
             FROM pg_catalog.pg_proc WHERE proname = 'mood_id') p"
        ),
        ["public.mood", "s2.color", "public.mood[]"]
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT pg_catalog.concat_ws('|', pg_catalog.pg_get_function_arguments(oid), \
             pg_catalog.pg_get_function_result(oid), oid::pg_catalog.regprocedure) \
             FROM pg_catalog.pg_proc WHERE proname = 'mood_id'"
        ),
        "m public.mood, c s2.color, ms public.mood[]|public.mood|\
         public.mood_id(public.mood,s2.color,public.mood[])"
    );
    ok(
        &mut s,
        "CREATE FUNCTION public.mood_n(public.mood) RETURNS integer LANGUAGE sql \
         AS $_$ SELECT CASE WHEN $1 = 'ok' THEN 1 ELSE 0 END $_$",
    );
    ok(
        &mut s,
        "CREATE CAST (public.mood AS integer) WITH FUNCTION public.mood_n(public.mood)",
    );
    assert_eq!(one(&mut s, "SELECT ('bad'::public.mood)::integer"), "0");
    // a return type written bare is the one the path reached when made
    ok(&mut s, "SET search_path = s2");
    ok(
        &mut s,
        "CREATE FUNCTION pal() RETURNS color LANGUAGE sql AS $$ SELECT 'red'::s2.color $$",
    );
    ok(&mut s, "SET search_path = public");
    assert_eq!(
        one(
            &mut s,
            "SELECT pg_get_function_result('s2.pal'::regproc), s2.pal()"
        ),
        "s2.color|red"
    );
    // on the path, each name is bare again
    ok(&mut s, "SET search_path = s2, public");
    assert_eq!(
        one(
            &mut s,
            "SELECT 'mood_id(mood,color,mood[])'::regprocedure::text, \
             'mood_id(mood,color,mood[])'::regprocedure::oid \
             = (SELECT oid FROM pg_proc WHERE proname = 'mood_id')"
        ),
        "mood_id(mood,color,mood[])|t"
    );
    // made on the path, dropped as `pg_dump --clean` writes it
    ok(&mut s, "SET search_path = public");
    ok(
        &mut s,
        "CREATE FUNCTION mood_k(mood) RETURNS int LANGUAGE sql AS $$ SELECT 1 $$",
    );
    ok(
        &mut s,
        "SELECT pg_catalog.set_config('search_path', '', false)",
    );
    ok(&mut s, "DROP FUNCTION public.mood_k(public.mood)");
    assert_eq!(
        one(
            &mut s,
            "SELECT count(*) FROM pg_catalog.pg_proc WHERE proname = 'mood_k'"
        ),
        "0"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
