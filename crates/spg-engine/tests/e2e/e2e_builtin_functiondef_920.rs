//! 9.2.0 — built-in functions as psql's `\sf` and `\df+` read them:
//! `pg_get_functiondef` answered NULL for every built-in, the attributes it
//! prints (prosrc, procost, proleakproof, prolang, prosupport, proparallel)
//! were a plain internal function's, and `pg_function_is_visible` and the
//! regproc cast did not know the functions outside the main list. Expected
//! values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn built_in_definitions_read_as_postgresql_writes_them() {
    let mut e = Engine::new();
    for (sql, want) in [
        (
            "SELECT replace(pg_get_functiondef(oid), E'\\n', '~') FROM pg_proc \
             WHERE oid IN (438, 1067, 1215, 1686, 3101, 4302) ORDER BY oid",
            "CREATE OR REPLACE FUNCTION pg_catalog.num_nulls(VARIADIC \"any\")~ \
             RETURNS integer~ LANGUAGE internal~ IMMUTABLE PARALLEL SAFE~AS \
             $function$pg_num_nulls$function$~\nCREATE OR REPLACE FUNCTION \
             pg_catalog.generate_series(integer, integer)~ RETURNS SETOF integer~ \
             LANGUAGE internal~ IMMUTABLE PARALLEL SAFE STRICT SUPPORT generate_series_int4_support~AS \
             $function$generate_series_int4$function$~\nCREATE OR REPLACE \
             FUNCTION pg_catalog.obj_description(oid, name)~ RETURNS text~ \
             LANGUAGE sql~ STABLE PARALLEL SAFE STRICT~BEGIN ATOMIC~ SELECT \
             pg_description.description~    FROM pg_description~   WHERE ((pg_description.objoid \
             = $1) AND (pg_description.classoid = ( SELECT pg_class.oid~            FROM \
             pg_class~           WHERE ((pg_class.relname = $2) AND (pg_class.relnamespace \
             = ('pg_catalog'::regnamespace)::oid)))) AND (pg_description.objsubid \
             = 0));~END~\nCREATE OR REPLACE FUNCTION pg_catalog.pg_get_keywords(OUT \
             word text, OUT catcode \"char\", OUT barelabel boolean, OUT catdesc \
             text, OUT baredesc text)~ RETURNS SETOF record~ LANGUAGE internal~ \
             STABLE PARALLEL SAFE STRICT COST 10 ROWS 500~AS $function$pg_get_keywords$function$~\nCREATE \
             OR REPLACE FUNCTION pg_catalog.rank()~ RETURNS bigint~ LANGUAGE \
             internal~ WINDOW IMMUTABLE PARALLEL SAFE SUPPORT window_rank_support~AS \
             $function$window_rank$function$~\nCREATE OR REPLACE FUNCTION \
             pg_catalog.koi8r_to_mic(integer, integer, cstring, internal, \
             integer, boolean)~ RETURNS integer~ LANGUAGE c~ IMMUTABLE PARALLEL \
             SAFE STRICT~AS '$libdir/cyrillic_and_mic', $function$koi8r_to_mic$function$~",
        ),
        (
            "SELECT pg_get_functiondef(2147)",
            "ERROR: \"count\" is an aggregate function",
        ),
        (
            "SELECT proname, prosrc, procost, proleakproof, prolang, prosupport, proparallel \
             FROM pg_proc WHERE oid IN (60, 77, 879, 1686, 2511, 3168) ORDER BY oid",
            "booleq|booleq|1|t|12|-|s\nint4|chartoi4|1|f|12|-|s\nlpad||1|f|14|-|s\n\
             pg_get_keywords|pg_get_keywords|10|f|12|-|s\npg_cursor|pg_cursor|1|f|12|-|r\n\
             array_replace|array_replace|1|f|12|-|s",
        ),
        (
            "SELECT prosupport FROM pg_proc WHERE proname = 'array_append'",
            "array_append_support",
        ),
        // a dotted name: a quoted part as written, an unquoted one folded
        (
            "SELECT '\"pg_catalog\".now'::regproc, 'PG_CATALOG.NOW'::regproc, \
             ' pg_catalog . now '::regproc, to_regproc('nosuch.now'), \
             to_regproc('\"pg_catalog\".\"now\"')",
            "now|now|now||now",
        ),
        (
            "SELECT 'pg_catalog.generate_series'::regproc",
            "ERROR: more than one function named \"pg_catalog.generate_series\"",
        ),
        (
            "SELECT pg_get_function_sqlbody(879)",
            "RETURN lpad($1, $2, ' '::text)",
        ),
        (
            "SELECT count(*) FROM pg_proc WHERE pg_function_is_visible(oid) IS NULL",
            "0",
        ),
        (
            "SELECT 'pg_timezone_names'::regproc::oid, to_regproc('RI_FKey_check_ins'), \
             to_regproc('\"RI_FKey_check_ins\"')::oid, pg_function_is_visible(2510), \
             'json_object_keys'::regproc::oid",
            "2856||1644|t|3957",
        ),
    ] {
        let got = run(&mut e, sql);
        assert!(
            got == want || got.ends_with(want.trim_start_matches("ERROR: ")),
            "{sql}\n{got}"
        );
    }
}
