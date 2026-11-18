//! A user function in `public` named like a built-in: a bare call reaches
//! the built-in, `pg_catalog` coming first on the path, and is typed as the
//! built-in, not as the user function; a call written `public.f` keeps its
//! schema in a stored default, or a restore would reach the built-in. Every
//! expected value is PostgreSQL 18.6's.

use spg_engine::{Engine, QueryResult};

fn one(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}")) {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| {
                (r.values.iter())
                    .map(spg_engine::eval::value_to_text)
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect::<Vec<_>>()
            .join("\n"),
        other => panic!("{sql}: {other:?}"),
    }
}

fn engine() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "create function abs(int) returns text language sql as $$select 'user'$$",
        "create function length(text) returns text language sql immutable as $$select 'ulen'$$",
        "create function myf(text) returns text language sql immutable as $$select 'm'$$",
    ] {
        e.execute(sql).unwrap();
    }
    e
}

#[test]
fn a_bare_call_is_typed_as_the_builtin_it_reaches() {
    let mut e = engine();
    assert_eq!(
        one(
            &mut e,
            "select abs(-1), pg_typeof(abs(-1)), public.abs(-1), pg_typeof(public.abs(-1)), \
             length('ab'), pg_typeof(length('ab')), public.length('ab'), \
             pg_typeof(public.length('ab'))"
        ),
        "1|integer|user|text|2|integer|ulen|text"
    );
}

#[test]
fn a_default_keeps_the_schema_a_builtin_namesake_needs() {
    let mut e = engine();
    e.execute(
        "create table u4 (k text default public.length('x'), m text default public.myf('y'), \
         n int default pg_catalog.length('z'))",
    )
    .unwrap();
    assert_eq!(
        one(
            &mut e,
            "select pg_get_expr(adbin, adrelid) from pg_attrdef \
             where adrelid = 'u4'::regclass order by adnum"
        ),
        "public.length('x'::text)\nmyf('y'::text)\nlength('z'::text)"
    );
}
