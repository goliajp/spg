//! 9.2.0 — a call given a FROM item's whole row (`f(t)`) that no function
//! of its name takes is refused before the scan, naming the row type as
//! PostgreSQL 18.6 does: SPG said nothing over an empty table, named the
//! type `unknown`, and called a user function declared for another type
//! with the row (`onlyint(b)` answered 1). Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

const HINT: &str = "\nHINT:  No function matches the given name and argument types. You might need to add explicit type casts.";

#[test]
fn a_row_no_function_takes_is_refused_by_its_type() {
    let mut e = Engine::new();
    for sql in [
        "CREATE SCHEMA s9",
        "CREATE TABLE s9.t (a int)",
        "INSERT INTO s9.t VALUES (1)",
        "CREATE TABLE fa (id int, v text)",
        "INSERT INTO fa VALUES (1, 'a')",
        "CREATE TABLE fe (id int, v text)",
        "CREATE VIEW fv AS SELECT * FROM fa",
        "CREATE FUNCTION onlyint(int) RETURNS int LANGUAGE sql AS 'select 1'",
        "CREATE FUNCTION rf(fa) RETURNS int LANGUAGE sql AS 'select 1'",
        "CREATE FUNCTION rr(record) RETURNS int LANGUAGE plpgsql AS 'begin return 2; end'",
        "CREATE FUNCTION ra(anyelement) RETURNS int LANGUAGE sql AS 'select 3'",
        "CREATE FUNCTION rm(int, fa) RETURNS int LANGUAGE sql AS 'select 4'",
        "CREATE FUNCTION r2(fa, int) RETURNS int LANGUAGE sql AS 'select 5'",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    let refused = |sig: &str| format!("ERROR:  42883: function {sig} does not exist{HINT}");
    for (sql, want) in [
        ("SELECT nosuch(b) FROM s9.t b", refused("nosuch(s9.t)")),
        ("SELECT nosuch(b) FROM fa b", refused("nosuch(fa)")),
        ("SELECT nosuch(b) FROM fe b", refused("nosuch(fe)")),
        (
            "SELECT nosuch(b) FROM fa b WHERE false",
            refused("nosuch(fa)"),
        ),
        (
            "SELECT nosuch(b, 1) FROM fa b",
            refused("nosuch(fa, integer)"),
        ),
        ("SELECT nosuch(fa) FROM fa", refused("nosuch(fa)")),
        ("SELECT nosuch(w) FROM fv w", refused("nosuch(fv)")),
        // a column named as the item is comes first
        ("SELECT nosuch(v) FROM fv v", refused("nosuch(text)")),
        (
            "SELECT nosuch(x) FROM (SELECT 1 AS a) x",
            refused("nosuch(record)"),
        ),
        (
            "WITH c AS (SELECT 1 AS x) SELECT nosuch(c) FROM c",
            refused("nosuch(record)"),
        ),
        ("SELECT 1 FROM fa b WHERE nosuch(b)", refused("nosuch(fa)")),
        ("SELECT upper(b) FROM fa b", refused("upper(fa)")),
        ("SELECT upper(b) FROM fe b", refused("upper(fe)")),
        ("SELECT length(b) FROM fa b", refused("length(fa)")),
        ("SELECT sum(b) FROM fa b", refused("sum(fa)")),
        ("SELECT onlyint(b) FROM fa b", refused("onlyint(fa)")),
        ("SELECT onlyint(b) FROM fe b", refused("onlyint(fe)")),
        ("SELECT rf(e) FROM fe e", refused("rf(fe)")),
        ("SELECT rm(b, 1) FROM fa b", refused("rm(fa, integer)")),
        (
            "SELECT public.nosuch(b) FROM fa b",
            refused("public.nosuch(fa)"),
        ),
        ("SELECT r2(b) FROM fa b", refused("r2(fa)")),
        ("SELECT r2(b) FROM fa b WHERE false", refused("r2(fa)")),
        // a type known only once a row is read is named when the call runs
        (
            "SELECT nosuch(b, 1 + 1) FROM fa b",
            refused("nosuch(fa, integer)"),
        ),
        (
            "SELECT nosuch(b, id + 1) FROM fa b",
            refused("nosuch(fa, integer)"),
        ),
        (
            "SELECT nosuch(j) FROM jsonb_each('{\"a\":1}') j",
            refused("nosuch(record)"),
        ),
        // what takes the row still does
        (
            "SELECT rf(b), rr(b), ra(b), rm(1, b) FROM fa b",
            "1|2|3|4".into(),
        ),
        ("SELECT count(b) FROM fa b", "1".into()),
        (
            "SELECT to_json(b), num_nulls(b) FROM fa b",
            "{\"id\":1,\"v\":\"a\"}|0".into(),
        ),
        ("SELECT max(b) FROM fa b", "(1,a)".into()),
        // a function's item is its value
        (
            "SELECT sum(abs(g)) FROM generate_series(1, 3) g",
            "6".into(),
        ),
        (
            "SELECT format('%s', b), coalesce(b, b) FROM fa b",
            "(1,a)|(1,a)".into(),
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
