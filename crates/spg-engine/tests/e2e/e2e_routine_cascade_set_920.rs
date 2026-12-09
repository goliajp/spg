//! 9.2.0 — what a DROP reaches through the routines calling what it
//! drops, as PostgreSQL 18.6 walks it: the objects a statement names are
//! one set, an object reached twice is listed and taken once, under the
//! first object found holding it, a call inside an INSERT, UPDATE, DELETE
//! or MERGE of a BEGIN ATOMIC body is a dependency, and an aggregate
//! folding through a routine is listed as a function. Expected values are
//! PostgreSQL 18.6's.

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

fn refused(what: &str, lines: &str) -> String {
    let them = if what.starts_with("desired") {
        "them"
    } else {
        "it"
    };
    format!(
        "ERROR 2BP01 cannot drop {what} because other objects depend on {them}\n\
         DETAIL:  {lines}\n\
         HINT:  Use DROP ... CASCADE to drop the dependent objects too."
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

const CHAIN: &[&str] = &[
    "CREATE FUNCTION k() RETURNS int LANGUAGE sql RETURN 1",
    "CREATE FUNCTION u1() RETURNS int LANGUAGE sql RETURN k()",
];

/// A statement naming a routine and the routine it calls drops both, in
/// either order; what depends on the set from outside it holds it back,
/// and CASCADE lists only that.
#[test]
fn the_routines_a_drop_names_are_one_set() {
    let mut e = Engine::new();
    run(&mut e, CHAIN);
    run(&mut e, &["DROP FUNCTION k(), u1()"]);
    assert_eq!(procs(&mut e, "'k', 'u1'"), "");
    run(&mut e, CHAIN);
    run(&mut e, &["DROP FUNCTION u1(), k()"]);
    assert_eq!(procs(&mut e, "'k', 'u1'"), "");
    run(&mut e, CHAIN);
    run(
        &mut e,
        &[
            "CREATE FUNCTION u2() RETURNS int LANGUAGE sql RETURN u1()",
            "CREATE VIEW v1 AS SELECT u2() AS x",
        ],
    );
    assert_eq!(
        one(&mut e, "DROP FUNCTION k(), u1()"),
        refused(
            "desired object(s)",
            "function u2() depends on function u1()\nview v1 depends on function u2()"
        )
    );
    let _ = notices(&mut e);
    run(&mut e, &["DROP FUNCTION k(), u1() CASCADE"]);
    assert_eq!(
        notices(&mut e),
        ["drop cascades to 2 other objects\n\
          DETAIL:  drop cascades to function u2()\n\
          drop cascades to view v1"]
    );
    assert_eq!(procs(&mut e, "'k', 'u1', 'u2'"), "");
}

/// A view, a default, a CHECK and an index each calling both a routine
/// and the routine calling it are listed once, under the first, and
/// CASCADE takes each once.
#[test]
fn an_object_reached_twice_is_taken_once() {
    let mut e = Engine::new();
    run(
        &mut e,
        &[
            "CREATE FUNCTION k() RETURNS int LANGUAGE sql IMMUTABLE RETURN 1",
            "CREATE FUNCTION u1() RETURNS int LANGUAGE sql IMMUTABLE RETURN k()",
            "CREATE VIEW vb AS SELECT k() AS a, u1() AS b",
            "CREATE TABLE tc (a int DEFAULT (k() + u1()), b int, \
             CONSTRAINT cb CHECK (b > k() AND b > u1()))",
            "CREATE INDEX ib ON tc ((a + k() + u1()))",
        ],
    );
    assert_eq!(
        one(&mut e, "DROP FUNCTION k()"),
        refused(
            "function k()",
            "function u1() depends on function k()\n\
             view vb depends on function k()\n\
             default value for column a of table tc depends on function k()\n\
             constraint cb on table tc depends on function k()\n\
             index ib depends on function k()"
        )
    );
    let _ = notices(&mut e);
    run(&mut e, &["DROP FUNCTION k() CASCADE"]);
    assert_eq!(
        notices(&mut e),
        ["drop cascades to 5 other objects\n\
          DETAIL:  drop cascades to function u1()\n\
          drop cascades to view vb\n\
          drop cascades to default value for column a of table tc\n\
          drop cascades to constraint cb on table tc\n\
          drop cascades to index ib"]
    );
    assert_eq!(procs(&mut e, "'k', 'u1'"), "");
    assert_eq!(
        one(
            &mut e,
            "SELECT count(*) FROM pg_class WHERE relname IN ('vb', 'ib')"
        ),
        "0"
    );
    run(&mut e, &["INSERT INTO tc VALUES (DEFAULT, 0)"]);
    assert_eq!(one(&mut e, "SELECT a IS NULL FROM tc"), "true");
}

/// The objects a routine's dependents depend on are listed after it, the
/// first made first, each under the first object found holding it.
#[test]
fn the_cascade_lists_as_postgresql_walks_it() {
    let mut e = Engine::new();
    run(&mut e, CHAIN);
    run(
        &mut e,
        &[
            "CREATE VIEW w1 AS SELECT u1() AS a",
            "CREATE FUNCTION u2() RETURNS int LANGUAGE sql RETURN u1() + k()",
            "CREATE VIEW w2 AS SELECT u2() AS a",
            "CREATE VIEW w3 AS SELECT k() AS a, u1() AS b",
            "CREATE FUNCTION u3() RETURNS int LANGUAGE sql RETURN k()",
        ],
    );
    assert_eq!(
        one(&mut e, "DROP FUNCTION k()"),
        refused(
            "function k()",
            "function u1() depends on function k()\n\
             view w1 depends on function u1()\n\
             function u2() depends on function k()\n\
             view w2 depends on function u2()\n\
             view w3 depends on function k()\n\
             function u3() depends on function k()"
        )
    );
    assert_eq!(
        one(&mut e, "DROP FUNCTION u1(), u3()"),
        refused(
            "desired object(s)",
            "view w1 depends on function u1()\n\
             function u2() depends on function u1()\n\
             view w2 depends on function u2()\n\
             view w3 depends on function u1()"
        )
    );
}

/// A call in an INSERT, UPDATE, DELETE, MERGE or RETURNING of a BEGIN
/// ATOMIC body makes the routine a dependent of the function called.
#[test]
fn a_call_in_an_atomic_bodys_dml_is_a_dependency() {
    let mut e = Engine::new();
    run(
        &mut e,
        &[
            "CREATE TABLE x (a int)",
            "CREATE FUNCTION k() RETURNS int LANGUAGE sql RETURN 1",
            "CREATE FUNCTION wi() RETURNS void LANGUAGE sql \
             BEGIN ATOMIC INSERT INTO x VALUES (k()); END",
            "CREATE FUNCTION wu() RETURNS void LANGUAGE sql \
             BEGIN ATOMIC UPDATE x SET a = k(); END",
            "CREATE FUNCTION wd() RETURNS void LANGUAGE sql \
             BEGIN ATOMIC DELETE FROM x WHERE a = k(); END",
            "CREATE FUNCTION wm() RETURNS void LANGUAGE sql BEGIN ATOMIC \
             MERGE INTO x USING (SELECT 1 AS b) s ON x.a = s.b \
             WHEN MATCHED THEN UPDATE SET a = k(); END",
            "CREATE FUNCTION wr() RETURNS int LANGUAGE sql \
             BEGIN ATOMIC INSERT INTO x VALUES (1) RETURNING k(); END",
        ],
    );
    assert_eq!(
        one(&mut e, "DROP FUNCTION k()"),
        refused(
            "function k()",
            "function wi() depends on function k()\n\
             function wu() depends on function k()\n\
             function wd() depends on function k()\n\
             function wm() depends on function k()\n\
             function wr() depends on function k()"
        )
    );
    run(&mut e, &["DROP FUNCTION k() CASCADE"]);
    assert_eq!(procs(&mut e, "'k', 'wi', 'wu', 'wd', 'wm', 'wr'"), "");
}

/// An aggregate folding through a routine that goes is listed as a
/// function under it, with the views calling the aggregate after it.
#[test]
fn an_aggregate_is_listed_under_the_routine_it_folds_through() {
    let mut e = Engine::new();
    run(
        &mut e,
        &[
            "CREATE FUNCTION k() RETURNS int LANGUAGE sql RETURN 1",
            "CREATE FUNCTION sf(int, int) RETURNS int LANGUAGE sql RETURN $1 + $2 + k()",
            "CREATE AGGREGATE ag(int) (sfunc = sf, stype = int, initcond = '0')",
            "CREATE VIEW va AS SELECT ag(a) FROM (VALUES (1)) s(a)",
            "CREATE FUNCTION c() RETURNS int LANGUAGE sql RETURN sf(1, 2)",
        ],
    );
    assert_eq!(
        one(&mut e, "DROP FUNCTION k()"),
        refused(
            "function k()",
            "function sf(integer,integer) depends on function k()\n\
             function ag(integer) depends on function sf(integer,integer)\n\
             view va depends on function ag(integer)\n\
             function c() depends on function sf(integer,integer)"
        )
    );
    let _ = notices(&mut e);
    run(&mut e, &["DROP FUNCTION k() CASCADE"]);
    assert_eq!(
        notices(&mut e),
        ["drop cascades to 4 other objects\n\
          DETAIL:  drop cascades to function sf(integer,integer)\n\
          drop cascades to function ag(integer)\n\
          drop cascades to view va\n\
          drop cascades to function c()"]
    );
    assert_eq!(procs(&mut e, "'k', 'sf', 'ag', 'c'"), "");
    run(
        &mut e,
        &[
            "CREATE TABLE t (a int)",
            "CREATE FUNCTION rt(int, int) RETURNS int LANGUAGE sql \
             RETURN $1 + (SELECT count(*) FROM t)::int",
            "CREATE AGGREGATE agt(int) (sfunc = rt, stype = int, initcond = '0')",
        ],
    );
    assert_eq!(
        one(&mut e, "DROP TABLE t"),
        refused(
            "table t",
            "function rt(integer,integer) depends on table t\n\
             function agt(integer) depends on function rt(integer,integer)"
        )
    );
}

/// At the end of a session, a CHECK and a default calling two routines
/// that read its temporary table go once, and both routines go with them.
#[test]
fn the_end_of_a_session_takes_a_shared_dependent_once() {
    let mut e = Engine::new();
    e.set_current_session(916_301);
    run(
        &mut e,
        &[
            "CREATE TEMP TABLE tt (v int)",
            "CREATE FUNCTION tf() RETURNS bigint LANGUAGE sql RETURN (SELECT count(*) FROM tt)",
            "CREATE FUNCTION tg() RETURNS bigint LANGUAGE sql RETURN (SELECT count(*) FROM tt)",
            "CREATE TABLE td (a int, b bigint DEFAULT tf() + tg(), \
             CONSTRAINT cd CHECK (a > tf() AND a > tg()))",
        ],
    );
    e.end_session(916_301);
    e.set_current_session(916_302);
    assert_eq!(procs(&mut e, "'tf', 'tg'"), "");
    assert_eq!(
        one(
            &mut e,
            "SELECT count(*) FROM pg_constraint WHERE conname = 'cd'"
        ),
        "0"
    );
    run(&mut e, &["INSERT INTO td VALUES (-1)"]);
    assert_eq!(one(&mut e, "SELECT b IS NULL FROM td"), "true");
}
