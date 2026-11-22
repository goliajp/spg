//! 9.2.0 — pg_depend records each object's edge to the schema it is in
//! (`n`), as PostgreSQL 18.6 does: a table, view, materialized view and
//! sequence (not an index), an enum, a domain and a composite type, a
//! function; and a user rule's edge to its table (`a`). SPG recorded
//! neither. Expected values are PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn an_object_depends_on_its_schema() {
    let mut e = Engine::new();
    for (sql, want) in [
        ("CREATE SCHEMA ds", ""),
        ("CREATE TABLE ds.t (a int)", ""),
        ("CREATE INDEX ti ON ds.t (a)", ""),
        ("CREATE VIEW ds.v AS SELECT a FROM ds.t", ""),
        ("CREATE MATERIALIZED VIEW ds.mv AS SELECT a FROM ds.t", ""),
        ("CREATE SEQUENCE ds.s", ""),
        ("CREATE TYPE ds.e AS ENUM ('x')", ""),
        ("CREATE DOMAIN ds.d AS int", ""),
        ("CREATE TYPE ds.c AS (x int)", ""),
        (
            "CREATE FUNCTION ds.f() RETURNS int LANGUAGE sql AS 'select 1'",
            "",
        ),
        ("CREATE RULE r AS ON INSERT TO ds.t DO ALSO NOTIFY ch", ""),
        (
            "SELECT classid::regclass, deptype, count(*) FROM pg_depend WHERE refclassid = 'pg_namespace'::regclass AND refobjid = 'ds'::regnamespace GROUP BY 1, 2 ORDER BY 1, 2",
            "pg_type|n|3\npg_proc|n|1\npg_class|n|4",
        ),
        (
            "SELECT deptype FROM pg_depend WHERE classid = 'pg_rewrite'::regclass AND objid = (SELECT oid FROM pg_rewrite WHERE rulename = 'r') AND refobjid = 'ds.t'::regclass",
            "a",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
