//! 9.2.0 — DROP SCHEMA and DROP TYPE reach the routines outside what they
//! drop, as PostgreSQL 18.6 walks them: a routine whose SQL-standard body
//! calls a function or reads a table of the schema, a function whose
//! signature or body uses the type, and what depends on those in turn.
//! RESTRICT refuses naming each, CASCADE takes each. A CALL in a BEGIN
//! ATOMIC body is refused. Expected values are PostgreSQL 18.6's.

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

fn notices(e: &mut Engine) -> Vec<String> {
    e.take_notices().into_iter().map(|n| n.message).collect()
}

fn refused(what: &str, lines: &[&str]) -> String {
    format!(
        "ERROR 2BP01 cannot drop {what} because other objects depend on it\n\
         DETAIL:  {}\n\
         HINT:  Use DROP ... CASCADE to drop the dependent objects too.",
        lines.join("\n")
    )
}

fn cascades(lines: &[&str]) -> String {
    let each: Vec<String> = lines
        .iter()
        .map(|l| format!("drop cascades to {l}"))
        .collect();
    format!(
        "drop cascades to {} other objects\nDETAIL:  {}",
        lines.len(),
        each.join("\n")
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

/// The routines outside a schema calling its functions or reading its
/// tables go with it, with the views, defaults and routines depending on
/// them; each is listed under the first of the schema's objects, the
/// first made first, holding it.
#[test]
fn drop_schema_takes_the_routines_outside_it() {
    let mut e = Engine::new();
    run(
        &mut e,
        &[
            "CREATE SCHEMA s",
            "CREATE TABLE s.t (v int)",
            "CREATE FUNCTION s.f() RETURNS int LANGUAGE sql RETURN 1",
            "CREATE FUNCTION s.g(int) RETURNS int LANGUAGE plpgsql AS \
             $$ BEGIN RETURN $1; END $$",
            "CREATE FUNCTION u1() RETURNS int LANGUAGE sql RETURN s.f()",
            "CREATE FUNCTION u2() RETURNS bigint LANGUAGE sql RETURN (SELECT count(*) FROM s.t)",
            "CREATE VIEW w1 AS SELECT u1() AS a",
            "CREATE FUNCTION u3() RETURNS int LANGUAGE sql RETURN u1() + s.g(2)",
            "CREATE FUNCTION u4() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT s.f(); END",
            "CREATE TABLE d (a int DEFAULT u1())",
            "CREATE FUNCTION s.h() RETURNS int LANGUAGE sql RETURN u1()",
        ],
    );
    let lines = [
        "table s.t",
        "function u2()",
        "function s.f()",
        "function u1()",
        "view w1",
        "default value for column a of table d",
        "function u4()",
        "function s.g(integer)",
        "function u3()",
        "function s.h()",
    ];
    assert_eq!(
        one(&mut e, "DROP SCHEMA s"),
        refused(
            "schema s",
            &[
                "table s.t depends on schema s",
                "function u2() depends on table s.t",
                "function s.f() depends on schema s",
                "function u1() depends on function s.f()",
                "view w1 depends on function u1()",
                "default value for column a of table d depends on function u1()",
                "function u4() depends on function s.f()",
                "function s.g(integer) depends on schema s",
                "function u3() depends on function s.g(integer)",
                "function s.h() depends on schema s",
            ]
        )
    );
    notices(&mut e);
    run(&mut e, &["DROP SCHEMA s CASCADE"]);
    assert_eq!(notices(&mut e), [cascades(&lines)]);
    assert_eq!(procs(&mut e, "'u1', 'u2', 'u3', 'u4', 'f', 'g', 'h'"), "");
    assert_eq!(
        one(&mut e, "SELECT count(*) FROM pg_class WHERE relname = 'w1'"),
        "0"
    );
    assert_eq!(
        one(
            &mut e,
            "SELECT coalesce(column_default, 'none') FROM information_schema.columns \
             WHERE table_name = 'd'"
        ),
        "none"
    );
}

/// A routine reached through two of the schema's objects is listed under
/// the later made, and a default of the schema's own table calling a
/// routine that goes is not listed.
#[test]
fn drop_schema_lists_under_the_last_made_and_skips_what_it_holds() {
    let mut e = Engine::new();
    run(
        &mut e,
        &[
            "CREATE SCHEMA sd",
            "CREATE FUNCTION sd.f() RETURNS int LANGUAGE sql RETURN 1",
            "CREATE FUNCTION ou() RETURNS int LANGUAGE sql RETURN sd.f()",
            "CREATE TABLE sd.t (a int DEFAULT ou())",
            "CREATE TABLE sd.t2 (a int)",
            "CREATE FUNCTION ov() RETURNS bigint LANGUAGE sql \
             RETURN (SELECT count(*) FROM sd.t2)",
            "CREATE FUNCTION ow() RETURNS bigint LANGUAGE sql RETURN ov() + ou()",
        ],
    );
    assert_eq!(
        one(&mut e, "DROP SCHEMA sd"),
        refused(
            "schema sd",
            &[
                "function sd.f() depends on schema sd",
                "function ou() depends on function sd.f()",
                "table sd.t depends on schema sd",
                "table sd.t2 depends on schema sd",
                "function ov() depends on table sd.t2",
                "function ow() depends on function ov()",
            ]
        )
    );
    notices(&mut e);
    run(&mut e, &["DROP SCHEMA sd CASCADE"]);
    assert_eq!(
        notices(&mut e),
        [cascades(&[
            "function sd.f()",
            "function ou()",
            "table sd.t",
            "table sd.t2",
            "function ov()",
            "function ow()",
        ])]
    );
    assert_eq!(procs(&mut e, "'f', 'ou', 'ov', 'ow'"), "");
}

/// A function outside taking a type the schema holds goes with it, as
/// does one whose body passes a literal of the type, with what calls it.
#[test]
fn drop_schema_takes_the_functions_of_its_types() {
    let mut e = Engine::new();
    run(
        &mut e,
        &[
            "CREATE SCHEMA st",
            "CREATE TYPE st.mood AS ENUM ('a', 'b')",
            "CREATE FUNCTION mf(st.mood) RETURNS int LANGUAGE sql RETURN 1",
            "CREATE FUNCTION mc() RETURNS int LANGUAGE sql RETURN mf('a')",
            "CREATE VIEW mv AS SELECT mc() AS x",
        ],
    );
    assert_eq!(
        one(&mut e, "DROP SCHEMA st"),
        refused(
            "schema st",
            &[
                "type st.mood depends on schema st",
                "function mf(st.mood) depends on type st.mood",
                "function mc() depends on type st.mood",
                "view mv depends on function mc()",
            ]
        )
    );
    notices(&mut e);
    run(&mut e, &["DROP SCHEMA st CASCADE"]);
    assert_eq!(
        notices(&mut e),
        [cascades(&[
            "type st.mood",
            "function mf(st.mood)",
            "function mc()",
            "view mv",
        ])]
    );
    assert_eq!(procs(&mut e, "'mf', 'mc'"), "");
    assert_eq!(
        one(&mut e, "SELECT count(*) FROM pg_class WHERE relname = 'mv'"),
        "0"
    );
}

const MOOD: &[&str] = &[
    "CREATE TYPE mood AS ENUM ('a', 'b')",
    "CREATE DOMAIN dm AS mood",
    "CREATE FUNCTION tf(mood) RETURNS int LANGUAGE sql RETURN 1",
    "CREATE FUNCTION td(dm) RETURNS int LANGUAGE sql RETURN 2",
    "CREATE FUNCTION c1() RETURNS int LANGUAGE sql RETURN tf('a')",
    "CREATE FUNCTION c3() RETURNS int LANGUAGE sql RETURN td('a')",
    "CREATE VIEW v1 AS SELECT c1() AS x",
    "CREATE FUNCTION c4() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT c3(); END",
];

/// A routine whose body passes a literal for a parameter of the type, or
/// of a domain over it, depends on the type, and what calls that routine
/// goes with it.
#[test]
fn drop_type_takes_the_routines_holding_its_values() {
    let mut e = Engine::new();
    run(&mut e, MOOD);
    assert_eq!(
        one(&mut e, "DROP TYPE mood"),
        refused(
            "type mood",
            &[
                "type dm depends on type mood",
                "function td(dm) depends on type dm",
                "function tf(mood) depends on type mood",
                "function c1() depends on type mood",
                "view v1 depends on function c1()",
                "function c3() depends on type mood",
                "function c4() depends on function c3()",
            ]
        )
    );
    assert_eq!(
        one(&mut e, "DROP DOMAIN dm"),
        refused(
            "type dm",
            &[
                "function td(dm) depends on type dm",
                "function c3() depends on type dm",
                "function c4() depends on function c3()",
            ]
        )
    );
    notices(&mut e);
    run(&mut e, &["DROP DOMAIN dm CASCADE"]);
    assert_eq!(
        notices(&mut e),
        [cascades(&[
            "function td(dm)",
            "function c3()",
            "function c4()"
        ])]
    );
    run(&mut e, &["DROP TYPE mood CASCADE"]);
    assert_eq!(
        notices(&mut e),
        [cascades(&["function tf(mood)", "function c1()", "view v1"])]
    );
    assert_eq!(procs(&mut e, "'tf', 'td', 'c1', 'c3', 'c4'"), "");
    assert_eq!(
        one(&mut e, "SELECT count(*) FROM pg_class WHERE relname = 'v1'"),
        "0"
    );
}

/// A cast to a composite type in a body is a dependency on it.
#[test]
fn drop_type_takes_a_routine_casting_to_it() {
    let mut e = Engine::new();
    run(
        &mut e,
        &[
            "CREATE TYPE pair AS (a int, b int)",
            "CREATE FUNCTION pf(pair) RETURNS int LANGUAGE sql RETURN 1",
            "CREATE FUNCTION pc() RETURNS int LANGUAGE sql RETURN pf(row(1,2)::pair)",
        ],
    );
    assert_eq!(
        one(&mut e, "DROP TYPE pair"),
        refused(
            "type pair",
            &[
                "function pf(pair) depends on type pair",
                "function pc() depends on type pair",
            ]
        )
    );
    notices(&mut e);
    run(&mut e, &["DROP TYPE pair CASCADE"]);
    assert_eq!(
        notices(&mut e),
        [cascades(&["function pf(pair)", "function pc()"])]
    );
    assert_eq!(procs(&mut e, "'pf', 'pc'"), "");
}

/// PostgreSQL 18.6 refuses a CALL in a BEGIN ATOMIC body.
#[test]
fn a_call_in_an_atomic_body_is_refused() {
    let mut e = Engine::new();
    run(
        &mut e,
        &["CREATE PROCEDURE p0() LANGUAGE sql BEGIN ATOMIC SELECT 1; END"],
    );
    let refusal = "ERROR 0A000 CALL is not yet supported in unquoted SQL function body";
    assert_eq!(
        one(
            &mut e,
            "CREATE PROCEDURE r() LANGUAGE sql BEGIN ATOMIC CALL p0(); END"
        ),
        refusal
    );
    assert_eq!(
        one(
            &mut e,
            "CREATE FUNCTION rf() RETURNS int LANGUAGE sql BEGIN ATOMIC CALL p0(); SELECT 1; END"
        ),
        refusal
    );
    assert_eq!(procs(&mut e, "'r', 'rf'"), "");
}

/// A routine an older release logged has a body of no known form and
/// takes no part: the schema's drop leaves it, as DROP FUNCTION does.
#[test]
fn a_routine_an_older_release_logged_is_not_walked() {
    let mut e = Engine::new();
    run(
        &mut e,
        &[
            "CREATE SCHEMA so",
            "CREATE FUNCTION so.f() RETURNS int LANGUAGE sql RETURN 1",
        ],
    );
    e.replay_as_older_release(true);
    run(
        &mut e,
        &["CREATE FUNCTION y() RETURNS int LANGUAGE sql RETURN so.f()"],
    );
    e.replay_as_older_release(false);
    notices(&mut e);
    run(&mut e, &["DROP SCHEMA so CASCADE"]);
    assert_eq!(notices(&mut e), ["drop cascades to function so.f()"]);
    assert_eq!(procs(&mut e, "'f', 'y'"), "y");
}
