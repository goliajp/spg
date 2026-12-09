//! 9.2.0 — a SQL-standard body depends on the user types and functions it
//! bound when its routine was made, as PostgreSQL 18.6 records them: a
//! bare name reached a built-in then and depends on nothing, whatever the
//! search path reaches at the DROP; an array cast depends on the type's
//! array; a body calling a function of a quoted mixed-case name depends
//! on it; a DROP TABLE reaches each object once. Expected values are PostgreSQL
//! 18.6's.

use spg_engine::{Engine, QueryResult};

fn one(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => rows
            .iter()
            .map(|r| spg_engine::eval::value_to_text(&r.values[0]))
            .collect::<Vec<_>>()
            .join(","),
        Ok(_) => String::new(),
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            let mut msg = msg.as_str();
            while let Some(l) = ["unsupported: ", "eval: "]
                .into_iter()
                .find(|l| msg.starts_with(l))
            {
                msg = &msg[l.len()..];
            }
            format!("ERROR {code} {msg}")
        }
    }
}

fn run(e: &mut Engine, sqls: &[&str]) {
    for sql in sqls {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
}

fn refused(what: &str, lines: &[&str]) -> String {
    format!(
        "ERROR 2BP01 cannot drop {what} because other objects depend on it\n\
         DETAIL:  {}\n\
         HINT:  Use DROP ... CASCADE to drop the dependent objects too.",
        lines.join("\n")
    )
}

fn procs(e: &mut Engine, names: &str) -> String {
    one(
        e,
        &format!(
            "SELECT coalesce(string_agg(proname, ',' ORDER BY proname), '') FROM pg_proc \
             WHERE proname IN ({names})"
        ),
    )
}

/// A user type named like a built-in, ahead on the path at the DROP, does
/// not take the routines whose bodies cast to the built-in or call a
/// built-in its function shares a name with.
#[test]
fn a_bare_name_in_a_body_is_no_user_object() {
    let mut e = Engine::new();
    run(
        &mut e,
        &[
            "CREATE SCHEMA s3",
            "CREATE TYPE s3.uuid AS ENUM ('u')",
            "CREATE FUNCTION s3.length(a s3.uuid) RETURNS int LANGUAGE sql RETURN 7",
            "SET search_path = s3, public",
            "CREATE FUNCTION public.u1() RETURNS text LANGUAGE sql BEGIN ATOMIC \
             SELECT '00000000-0000-0000-0000-000000000000'::uuid::text; END",
            "CREATE FUNCTION public.u2() RETURNS int LANGUAGE sql RETURN length('abc')",
            "CREATE FUNCTION public.u3() RETURNS text LANGUAGE sql RETURN 'u'::s3.uuid::text",
        ],
    );
    assert_eq!(
        one(&mut e, "SELECT public.u2()"),
        "3",
        "length('abc') is the built-in"
    );
    assert_eq!(
        one(&mut e, "DROP TYPE s3.uuid"),
        refused(
            "type s3.uuid",
            &[
                "function length(s3.uuid) depends on type s3.uuid",
                "function u3() depends on type s3.uuid",
            ]
        )
    );
    run(&mut e, &["DROP TYPE s3.uuid CASCADE", "RESET search_path"]);
    assert_eq!(procs(&mut e, "'u1','u2','u3'"), "u1,u2");

    let mut e = Engine::new();
    run(
        &mut e,
        &[
            "CREATE SCHEMA s",
            "CREATE TYPE s.text AS ENUM ('a')",
            "SET search_path = s, public",
            "CREATE FUNCTION public.f1(x int) RETURNS text LANGUAGE sql BEGIN ATOMIC \
             SELECT x::text; END",
            "CREATE FUNCTION public.f2() RETURNS text LANGUAGE sql RETURN lower('A'::text)",
            "CREATE FUNCTION public.f3() RETURNS s.text LANGUAGE sql RETURN 'a'::s.text",
            "DROP TYPE s.text CASCADE",
            "RESET search_path",
        ],
    );
    assert_eq!(procs(&mut e, "'f1','f2','f3'"), "f1,f2");
}

/// A body casting to the type's array depends on the array; one casting an
/// ARRAY constructor casts each element to the type.
#[test]
fn an_array_cast_in_a_body_depends_on_the_type() {
    let mut e = Engine::new();
    run(
        &mut e,
        &[
            "CREATE TYPE mood AS ENUM ('happy','sad')",
            "CREATE FUNCTION g1() RETURNS int LANGUAGE sql BEGIN ATOMIC \
             SELECT cardinality('{happy}'::mood[]); END",
            "CREATE FUNCTION g2() RETURNS int LANGUAGE sql \
             RETURN cardinality(ARRAY['sad']::mood[])",
            "CREATE FUNCTION g3() RETURNS text LANGUAGE sql RETURN 'happy'::mood::text",
        ],
    );
    assert_eq!(
        one(&mut e, "DROP TYPE mood"),
        refused(
            "type mood",
            &[
                "function g1() depends on type mood[]",
                "function g2() depends on type mood",
                "function g3() depends on type mood",
            ]
        )
    );
    run(&mut e, &["DROP TYPE mood CASCADE"]);
    assert_eq!(procs(&mut e, "'g1','g2','g3'"), "");
}

/// A function of a quoted mixed-case name: a body calling it depends on
/// it.
#[test]
fn a_mixed_case_call_in_a_body_depends_on_it() {
    let mut e = Engine::new();
    run(
        &mut e,
        &[
            "CREATE FUNCTION \"Fn\"(x int) RETURNS int LANGUAGE sql RETURN x + 1",
            "CREATE FUNCTION h1() RETURNS int LANGUAGE sql RETURN \"Fn\"(1)",
        ],
    );
    assert_eq!(one(&mut e, "SELECT h1()"), "2");
    let refusal = one(&mut e, "DROP FUNCTION \"Fn\"(int)");
    assert!(
        refusal.starts_with("ERROR 2BP01 cannot drop function")
            && refusal.contains("\nDETAIL:  function h1() depends on function "),
        "{refusal}"
    );
    run(&mut e, &["DROP FUNCTION \"Fn\"(int) CASCADE"]);
    assert_eq!(procs(&mut e, "'h1','Fn'"), "");
}

/// A routine reached through a table and through a function taking the
/// table's row type is reached once, listed under the table, and the
/// index calling it is dropped once; so is one reached through two
/// tables of one DROP.
#[test]
fn drop_table_reaches_each_object_once() {
    let mut e = Engine::new();
    run(
        &mut e,
        &[
            "CREATE TABLE t1 (a int)",
            "CREATE FUNCTION f1(r t1) RETURNS int LANGUAGE sql RETURN 1",
            "CREATE FUNCTION h(i int) RETURNS int IMMUTABLE LANGUAGE sql BEGIN ATOMIC \
             SELECT i + f1(NULL) + (SELECT count(*)::int FROM t1); END",
            "CREATE TABLE x (a int)",
            "CREATE INDEX xi ON x ((h(a)))",
            "INSERT INTO x VALUES (1)",
        ],
    );
    assert_eq!(
        one(&mut e, "DROP TABLE t1"),
        refused(
            "table t1",
            &[
                "function f1(t1) depends on type t1",
                "function h(integer) depends on table t1",
                "index xi depends on function h(integer)",
            ]
        )
    );
    assert_eq!(one(&mut e, "DROP TABLE t1 CASCADE"), "");
    assert_eq!(procs(&mut e, "'f1','h'"), "");
    run(
        &mut e,
        &[
            "CREATE TABLE t2 (a int)",
            "CREATE TABLE t3 (a int)",
            "CREATE FUNCTION f2(r t2) RETURNS int LANGUAGE sql RETURN 2",
            "CREATE FUNCTION f3(r t3) RETURNS int LANGUAGE sql RETURN 3",
            "CREATE FUNCTION k(i int) RETURNS int IMMUTABLE LANGUAGE sql \
             RETURN i + f2(NULL) + f3(NULL)",
            "CREATE INDEX xk ON x ((k(a)))",
        ],
    );
    assert_eq!(one(&mut e, "DROP TABLE t2, t3 CASCADE"), "");
    assert_eq!(procs(&mut e, "'f2','f3','k'"), "");
    assert_eq!(
        one(
            &mut e,
            "SELECT count(*) FROM pg_indexes WHERE tablename = 'x'"
        ),
        "0"
    );
}
