//! A call of a user function resolved the way PostgreSQL 18.6 resolves it:
//! among overloads, an exact match, else the ones the arguments reach by
//! implicit conversion, narrowed by preferred types and by the categories
//! an untyped literal can take; defaults and VARIADIC spread to the call;
//! the search path's order. A call no overload or several fit is refused
//! before any row is read, and a stored definition writes the conversion
//! of each argument to its parameter type. Every expectation is live
//! PostgreSQL 18.6's answer.

use spg_engine::{Engine, QueryResult};

fn ok(e: &mut Engine, sql: &str) {
    e.execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
}

fn outcome(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => rows
            .iter()
            .map(|r| {
                let vals: Vec<String> = r
                    .values
                    .iter()
                    .map(spg_engine::eval::value_to_text)
                    .collect();
                vals.join("|")
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Ok(_) => String::from("ok"),
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            format!("{code} {}", msg.lines().next().unwrap_or_default())
        }
    }
}

fn seeded() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE TYPE mood AS ENUM ('a', 'b')",
        "CREATE DOMAIN posint AS integer CHECK (VALUE > 0)",
        "CREATE SCHEMA s1",
        "CREATE TABLE u (s smallint, i integer, b bigint, n numeric, r real, t text, \
         v varchar(3), c char(2), m mood, p posint)",
        "CREATE FUNCTION dbl(integer) RETURNS integer LANGUAGE sql IMMUTABLE AS 'SELECT $1 * 2'",
        "CREATE FUNCTION dbl(numeric) RETURNS numeric LANGUAGE sql IMMUTABLE AS 'SELECT $1 * 2'",
        "CREATE FUNCTION one(text) RETURNS text LANGUAGE sql IMMUTABLE AS 'SELECT $1'",
        "CREATE FUNCTION tri(integer) RETURNS integer LANGUAGE sql IMMUTABLE AS 'SELECT $1 * 3'",
        "CREATE FUNCTION f2(integer, integer) RETURNS text LANGUAGE sql AS $$SELECT 'ii'$$",
        "CREATE FUNCTION f2(numeric, numeric) RETURNS text LANGUAGE sql AS $$SELECT 'nn'$$",
        "CREATE FUNCTION f2(text, integer) RETURNS text LANGUAGE sql AS $$SELECT 'ti'$$",
        "CREATE FUNCTION g(bigint) RETURNS text LANGUAGE sql AS $$SELECT 'big'$$",
        "CREATE FUNCTION g(double precision) RETURNS text LANGUAGE sql AS $$SELECT 'dp'$$",
        "CREATE FUNCTION h(text) RETURNS text LANGUAGE sql AS $$SELECT 'text'$$",
        "CREATE FUNCTION h(varchar) RETURNS text LANGUAGE sql AS $$SELECT 'varchar'$$",
        "CREATE FUNCTION k(integer) RETURNS text LANGUAGE sql AS $$SELECT 'int'$$",
        "CREATE FUNCTION k(date) RETURNS text LANGUAGE sql AS $$SELECT 'date'$$",
        "CREATE FUNCTION e1(mood) RETURNS text LANGUAGE sql AS $$SELECT 'mood'$$",
        "CREATE FUNCTION e1(text) RETURNS text LANGUAGE sql AS $$SELECT 'text'$$",
        "CREATE FUNCTION dm(posint) RETURNS text LANGUAGE sql AS $$SELECT 'posint'$$",
        "CREATE FUNCTION dm(bigint) RETURNS text LANGUAGE sql AS $$SELECT 'bigint'$$",
        "CREATE FUNCTION df(a integer, b integer DEFAULT 1) RETURNS text LANGUAGE sql \
         AS $$SELECT 'df-ii'$$",
        "CREATE FUNCTION df(a numeric) RETURNS text LANGUAGE sql AS $$SELECT 'df-n'$$",
        "CREATE FUNCTION dd(a integer) RETURNS text LANGUAGE sql AS $$SELECT 'dd1'$$",
        "CREATE FUNCTION dd(a integer, b integer DEFAULT 0) RETURNS text LANGUAGE sql \
         AS $$SELECT 'dd2'$$",
        "CREATE FUNCTION va(VARIADIC integer[]) RETURNS text LANGUAGE sql AS $$SELECT 'va-var'$$",
        "CREATE FUNCTION va(integer, integer) RETURNS text LANGUAGE sql AS $$SELECT 'va-ii'$$",
        "CREATE FUNCTION vn(VARIADIC numeric[]) RETURNS text LANGUAGE sql AS $$SELECT 'vn'$$",
        "CREATE FUNCTION nm(numeric) RETURNS text LANGUAGE sql AS $$SELECT 'nm'$$",
        "CREATE FUNCTION s1.q(integer) RETURNS text LANGUAGE sql AS $$SELECT 's1.q-int'$$",
        "CREATE FUNCTION q(numeric) RETURNS text LANGUAGE sql AS $$SELECT 'public.q-num'$$",
        "SET search_path = s1, public",
    ] {
        ok(&mut e, sql);
    }
    e
}

fn with_row() -> Engine {
    let mut e = seeded();
    ok(
        &mut e,
        "INSERT INTO public.u VALUES (1, 2, 3, 4.5, 5.5, 'tt', 'vv', 'cc', 'a', 7)",
    );
    e
}

const NOT_UNIQUE: &str = "42725 function";
const MISSING: &str = "42883 function";

#[test]
fn a_call_no_single_overload_fits_is_refused_over_no_rows() {
    let mut e = seeded();
    for (call, said) in [
        ("dbl(s)", "dbl(smallint) is not unique"),
        ("dbl(r)", "dbl(real) does not exist"),
        ("dbl(t)", "dbl(text) does not exist"),
        ("dbl('7')", "dbl(unknown) is not unique"),
        ("dbl(null)", "dbl(unknown) is not unique"),
        ("one(s)", "one(smallint) does not exist"),
        ("one(m)", "one(mood) does not exist"),
        ("tri(b)", "tri(bigint) does not exist"),
        ("f2(s, s)", "f2(smallint, smallint) is not unique"),
        ("f2(r, i)", "f2(real, integer) does not exist"),
        ("k('1')", "k(unknown) is not unique"),
        ("dm(i)", "dm(integer) is not unique"),
        ("dm('3')", "dm(unknown) is not unique"),
        ("df(s)", "df(smallint) is not unique"),
        ("dd(1)", "dd(integer) is not unique"),
        ("va(1.5, 2)", "va(numeric, integer) does not exist"),
        ("q(s)", "q(smallint) is not unique"),
        ("public.dbl(s)", "public.dbl(smallint) is not unique"),
    ] {
        let code = if said.ends_with("unique") {
            NOT_UNIQUE
        } else {
            MISSING
        };
        let sql = format!("SELECT {call} FROM u");
        assert_eq!(outcome(&mut e, &sql), format!("{code} {said}"), "{sql}");
    }
    // in WHERE, a CHECK and an index key alike
    let refused = format!("{NOT_UNIQUE} dbl(smallint) is not unique");
    for sql in [
        "SELECT 1 FROM u WHERE dbl(s) > 0",
        "CREATE TABLE ck2 (s smallint CHECK (dbl(s) > 0))",
        "CREATE INDEX ck_bad ON u (dbl(s))",
    ] {
        assert_eq!(outcome(&mut e, sql), refused, "{sql}");
    }
}

#[test]
fn the_overload_postgresql_chooses_is_the_one_that_runs() {
    let mut e = with_row();
    for (call, answer) in [
        ("dbl(b)", "6|numeric"),
        ("tri('4')", "12|integer"),
        ("g(s)", "dp|text"),
        ("g('1')", "dp|text"),
        ("g(null)", "dp|text"),
        ("f2(1, 2.5)", "nn|text"),
        ("f2('1', '2')", "ti|text"),
        ("f2(null, null)", "ti|text"),
        ("f2(n, i)", "nn|text"),
        ("f2(t, s)", "ti|text"),
        ("f2(i, null)", "ii|text"),
        ("h(v)", "varchar|text"),
        ("h(c)", "text|text"),
        ("h('x')", "text|text"),
        ("k(s)", "int|text"),
        ("e1(m)", "mood|text"),
        ("e1('a')", "text|text"),
        ("dm(p)", "posint|text"),
        ("dm(b)", "bigint|text"),
        ("df(1)", "df-ii|text"),
        ("df(1.5)", "df-n|text"),
        ("dd(1, 2)", "dd2|text"),
        ("va(1, 2)", "va-ii|text"),
        ("va(1)", "va-var|text"),
        ("va(1, 2, 3)", "va-var|text"),
        ("vn(1, 2.5)", "vn|text"),
        ("q(1)", "s1.q-int|text"),
        ("q(1.5)", "public.q-num|text"),
        ("q(b)", "public.q-num|text"),
    ] {
        let sql = format!("SELECT {call}, pg_typeof({call}) FROM u");
        assert_eq!(outcome(&mut e, &sql), answer, "{sql}");
    }
}

#[test]
fn a_view_writes_each_argument_converted_to_its_parameter() {
    let mut e = seeded();
    for (call, plain, pretty) in [
        ("one(v)", "one((v)::text)", "one(v::text)"),
        ("one('x')", "one('x'::text)", "one('x'::text)"),
        ("one(null)", "one(NULL::text)", "one(NULL::text)"),
        ("tri(s)", "tri((s)::integer)", "tri(s::integer)"),
        ("tri('4')", "tri(4)", "tri(4)"),
        ("f2(1, 2.5)", "f2((1)::numeric, 2.5)", "f2(1::numeric, 2.5)"),
        ("f2(v, i)", "f2((v)::text, i)", "f2(v::text, i)"),
        (
            "g('1')",
            "g('1'::double precision)",
            "g('1'::double precision)",
        ),
        ("nm('1')", "nm('1'::numeric)", "nm('1'::numeric)"),
        ("dm(p)", "dm(p)", "dm(p)"),
        (
            "va(1, 2, 3)",
            "va(VARIADIC ARRAY[1, 2, 3])",
            "va(VARIADIC ARRAY[1, 2, 3])",
        ),
        (
            "vn(s)",
            "vn(VARIADIC ARRAY[(s)::numeric])",
            "vn(VARIADIC ARRAY[s::numeric])",
        ),
        ("q(1.5)", "q(1.5)", "q(1.5)"),
        ("q(b)", "q((b)::numeric)", "q(b::numeric)"),
    ] {
        ok(&mut e, "DROP VIEW IF EXISTS public.uv");
        ok(
            &mut e,
            &format!("CREATE VIEW public.uv AS SELECT {call} AS x FROM u"),
        );
        let both = outcome(
            &mut e,
            "SELECT pg_get_viewdef('public.uv', false), pg_get_viewdef('public.uv', true)",
        );
        let want = format!(" SELECT {plain} AS x\n   FROM u;| SELECT {pretty} AS x\n   FROM u;");
        assert_eq!(both, want, "{call}");
    }
}

#[test]
fn a_stored_check_default_and_index_write_the_conversion() {
    let mut e = seeded();
    ok(
        &mut e,
        "CREATE TABLE public.ck (s smallint CHECK (tri(s) > 0), w text DEFAULT one('q'), \
         x integer DEFAULT tri('4'), n numeric DEFAULT g(2)::numeric)",
    );
    ok(&mut e, "CREATE INDEX ck_tri ON public.ck (tri(s))");
    assert_eq!(
        outcome(
            &mut e,
            "SELECT pg_get_constraintdef(oid) FROM pg_constraint \
             WHERE conrelid = 'public.ck'::regclass"
        ),
        "CHECK ((tri((s)::integer) > 0))"
    );
    assert_eq!(
        outcome(
            &mut e,
            "SELECT pg_get_expr(adbin, adrelid) FROM pg_attrdef \
             WHERE adrelid = 'public.ck'::regclass ORDER BY adnum"
        ),
        "one('q'::text)\ntri(4)\n(g((2)::double precision))::numeric"
    );
    assert_eq!(
        outcome(&mut e, "SELECT pg_get_indexdef('public.ck_tri'::regclass)"),
        "CREATE INDEX ck_tri ON public.ck USING btree (tri((s)::integer))"
    );
}

#[test]
fn the_choice_holds_where_the_arguments_carry_no_written_type() {
    let mut e = seeded();
    // a NULL of a type that converts, and a parameter's value
    ok(&mut e, "INSERT INTO public.u (s) VALUES (NULL)");
    assert_eq!(
        outcome(
            &mut e,
            "SELECT (dbl(b) IS NULL)::text, pg_typeof(dbl(b)) FROM u"
        ),
        "true|numeric"
    );
    ok(
        &mut e,
        "PREPARE pb(bigint) AS SELECT dbl($1), pg_typeof(dbl($1))",
    );
    assert_eq!(outcome(&mut e, "EXECUTE pb(3)"), "6|numeric");
    // a view keeps the overload it was made with under another path
    ok(&mut e, "CREATE VIEW public.qv AS SELECT q(i) AS x FROM u");
    ok(&mut e, "INSERT INTO public.u (i) VALUES (5)");
    ok(&mut e, "SET search_path = public");
    assert_eq!(
        outcome(&mut e, "SELECT pg_get_viewdef('public.qv')"),
        " SELECT s1.q(i) AS x\n   FROM u;"
    );
    assert_eq!(
        outcome(&mut e, "SELECT DISTINCT x FROM public.qv"),
        "s1.q-int"
    );
}
