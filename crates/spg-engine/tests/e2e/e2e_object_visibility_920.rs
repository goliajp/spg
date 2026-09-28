//! 9.2.0 — `pg_type_is_visible`, `pg_function_is_visible` and
//! `pg_table_is_visible` answer whether an object is the one its bare name
//! reaches on the search path.
//!
//! They answered NULL for every user type and function, and psql's `\dT`
//! and `\df` keep only what these call visible — so neither listed a
//! single user object (the published 9.1.0 too). Every expected answer
//! below is PostgreSQL 18.6's, measured.

use crate::e2e_engine_handles_920::{cells, root, write};

#[test]
fn an_object_is_visible_when_its_bare_name_reaches_it() {
    let r = root();
    let mut a = r.connect();
    for sql in [
        "CREATE TYPE mood AS ENUM ('a')",
        "CREATE DOMAIN posint AS int CHECK (VALUE > 0)",
        "CREATE TYPE pair AS (a int, b int)",
        "CREATE FUNCTION f1(x int) RETURNS int LANGUAGE sql AS 'SELECT x'",
        "CREATE SCHEMA hs",
        "CREATE TYPE hs.hidden AS ENUM ('h')",
        "CREATE FUNCTION hs.hf() RETURNS int LANGUAGE sql AS 'SELECT 1'",
    ] {
        write(&mut a, sql);
    }
    let types = "SELECT string_agg(typname || '=' || pg_type_is_visible(oid), ' ' ORDER BY typname) \
                 FROM pg_type WHERE typname IN ('mood', 'posint', 'pair', 'hidden')";
    let funcs = "SELECT string_agg(proname || '=' || pg_function_is_visible(oid), ' ' ORDER BY proname) \
                 FROM pg_proc WHERE proname IN ('f1', 'hf')";
    assert_eq!(
        cells(&mut a, types),
        "hidden=false mood=true pair=true posint=true"
    );
    assert_eq!(cells(&mut a, funcs), "f1=true hf=false");
    write(&mut a, "SET search_path = hs, public");
    assert_eq!(
        cells(&mut a, types),
        "hidden=true mood=true pair=true posint=true"
    );
    assert_eq!(cells(&mut a, funcs), "f1=true hf=true");
    // A name in an earlier schema hides the same name further along.
    for sql in [
        "CREATE TABLE public.tv (a int)",
        "CREATE TABLE hs.tv (a int)",
        "CREATE TYPE hs.mood AS ENUM ('z')",
    ] {
        write(&mut a, sql);
    }
    assert_eq!(
        cells(
            &mut a,
            "SELECT string_agg(n.nspname || '=' || pg_table_is_visible(c.oid), ' ' ORDER BY n.nspname) \
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.relname = 'tv'"
        ),
        "hs=true public=false"
    );
    assert_eq!(
        cells(
            &mut a,
            "SELECT string_agg(n.nspname || '=' || pg_type_is_visible(t.oid), ' ' ORDER BY n.nspname) \
             FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace WHERE t.typname = 'mood'"
        ),
        "hs=true public=false"
    );
    // A number that names nothing: NULL from all three.
    assert_eq!(
        cells(
            &mut a,
            "SELECT pg_type_is_visible(999999) IS NULL AND pg_function_is_visible(999999) IS NULL \
             AND pg_table_is_visible(999999) IS NULL"
        ),
        "true"
    );
}
