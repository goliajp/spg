//! 9.2.0 — `pg_prepared_statements` has PostgreSQL 18.6's eight columns:
//! the text the client sent, when it was prepared, the result's types, and
//! the generic and custom plans its executions took.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const ROWS: &str = "SELECT string_agg(concat_ws('|', name, statement, prepare_time <= now(), \
     parameter_types, result_types, from_sql, generic_plans, custom_plans), ',' ORDER BY name) \
     FROM pg_prepared_statements";

#[test]
fn prepared_statements_tell_their_text_types_and_plans() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "prepare p1 as select 1");
    ok(&mut s, "prepare p2(int) as select $1 + 1");
    ok(&mut s, "prepare p3(int, text) as select $1, $2, now()");
    ok(&mut s, "execute p1");
    ok(&mut s, "execute p2(1)");
    ok(&mut s, "execute p2(2)");
    assert_eq!(
        one(&mut s, ROWS),
        "p1|prepare p1 as select 1|t|{}|{integer}|t|1|0,\
         p2|prepare p2(int) as select $1 + 1|t|{integer}|{integer}|t|0|2,\
         p3|prepare p3(int, text) as select $1, $2, now()|t|{integer,text}|\
         {integer,text,\"timestamp with time zone\"}|t|0|0"
    );
    // five custom plans, then generic ones; plan_cache_mode overrides that
    for n in 3..=7 {
        ok(&mut s, &format!("execute p2({n})"));
    }
    ok(&mut s, "SET plan_cache_mode = force_custom_plan");
    ok(&mut s, "execute p1");
    ok(&mut s, "execute p2(8)");
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(name || ':' || generic_plans || ':' || custom_plans, ',' ORDER BY name) \
             FROM pg_prepared_statements WHERE name IN ('p1', 'p2')"
        ),
        "p1:2:0,p2:2:6"
    );
    // a statement without RETURNING has no result types
    ok(&mut s, "CREATE TEMP TABLE tt (x int)");
    ok(&mut s, "prepare e as insert into tt values (1)");
    ok(
        &mut s,
        "prepare f as insert into tt values (1) returning x, x::text",
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(name || ':' || coalesce(result_types::text, '-'), ',' ORDER BY name) \
             FROM pg_prepared_statements WHERE name IN ('e', 'f')"
        ),
        "e:-,f:{integer,text}"
    );
    // a PREPARE in a multi-statement message records the whole message
    assert_eq!(
        one(
            &mut s,
            "prepare x as select 1; prepare y as select 2; \
             SELECT string_agg(statement, ',') FROM pg_prepared_statements WHERE name IN ('x', 'y')"
        ),
        "prepare x as select 1; prepare y as select 2; \
         SELECT string_agg(statement, ',') FROM pg_prepared_statements WHERE name IN ('x', 'y'),\
         prepare x as select 1; prepare y as select 2; \
         SELECT string_agg(statement, ',') FROM pg_prepared_statements WHERE name IN ('x', 'y')"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A PREPARE sent among other statements of one message is read again,
/// once the search path changed its type names, from its own text, not
/// from the whole message it reports; PostgreSQL 18.6 answers 1.
#[test]
fn a_prepare_in_a_message_is_read_again_from_its_own_text() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(
        &mut s,
        "CREATE SCHEMA s3; CREATE TYPE s3.text AS ENUM ('a')",
    );
    let message = "SET search_path = s3, pg_catalog, public; PREPARE p AS SELECT 1 AS v;";
    ok(&mut s, message);
    assert_eq!(one(&mut s, "SET search_path = public; EXECUTE p;"), "1");
    assert_eq!(
        one(&mut s, "SELECT statement FROM pg_prepared_statements"),
        message
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
