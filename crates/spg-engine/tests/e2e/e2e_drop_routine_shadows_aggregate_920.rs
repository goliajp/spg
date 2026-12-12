//! 9.2.0 — a public routine whose signature a built-in aggregate or window
//! function also has (`public.max(integer)`, `public.row_number()`) is
//! hidden behind pg_catalog on the default path, so a dependency message
//! names it with its schema; with public ahead of pg_catalog, by its bare
//! name. Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

fn refused(what: &str, lines: &[String]) -> String {
    format!(
        "ERROR:  2BP01: cannot drop {what} because other objects depend on it\n\
         DETAIL:  {}\n\
         HINT:  Use DROP ... CASCADE to drop the dependent objects too.",
        lines.join("\n")
    )
}

#[test]
fn a_routine_an_aggregate_hides_is_named_with_its_schema() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE t (a int)",
        "CREATE FUNCTION public.max(integer) RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "CREATE FUNCTION public.g() RETURNS int BEGIN ATOMIC SELECT public.max(1); END",
        "CREATE VIEW v AS SELECT public.max(1) AS m",
        "CREATE FUNCTION public.row_number() RETURNS bigint LANGUAGE sql AS 'SELECT 1'",
        "CREATE DOMAIN d2 AS int DEFAULT public.row_number()",
        "CREATE FUNCTION public.sum(integer) RETURNS int BEGIN ATOMIC SELECT a FROM t; END",
        "CREATE FUNCTION public.rank() RETURNS bigint BEGIN ATOMIC SELECT a FROM t; END",
        "CREATE FUNCTION public.mymax(integer) RETURNS int BEGIN ATOMIC SELECT a FROM t; END",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    let max = |f: &str| {
        refused(
            &format!("function {f}"),
            &[
                format!("function g() depends on function {f}"),
                format!("view v depends on function {f}"),
            ],
        )
    };
    let on_t = |p: &str| {
        let lines: Vec<String> = ["sum(integer)", "rank()"]
            .iter()
            .map(|f| format!("function {p}{f} depends on table t"))
            .chain([String::from("function mymax(integer) depends on table t")])
            .collect();
        refused("table t", &lines)
    };
    let drop_max = "DROP FUNCTION public.max(integer)";
    assert_eq!(run(&mut e, drop_max), max("public.max(integer)"));
    assert_eq!(
        run(&mut e, "DROP FUNCTION public.row_number()"),
        refused(
            "function public.row_number()",
            &[String::from(
                "type d2 depends on function public.row_number()"
            )]
        )
    );
    assert_eq!(run(&mut e, "DROP TABLE t"), on_t("public."));
    // public ahead of pg_catalog reaches each by its bare name
    assert_eq!(run(&mut e, "SET search_path = public, pg_catalog"), "");
    assert_eq!(run(&mut e, drop_max), max("max(integer)"));
    assert_eq!(run(&mut e, "DROP TABLE t"), on_t(""));
}
