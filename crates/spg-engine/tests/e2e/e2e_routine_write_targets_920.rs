//! 9.2.0 — a `BEGIN ATOMIC` body that writes a table prints that table so
//! the printed body, run under the path it was printed under, writes the
//! same table: `public.t` and `s2.t` stay apart under a path that reaches
//! `s2.t` by its bare name. Expected rows and texts are PostgreSQL 18.6's.

use spg_engine::{Engine, QueryResult};

fn one(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => rows
            .iter()
            .map(|r| {
                r.values
                    .iter()
                    .map(spg_engine::eval::value_to_text)
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect::<Vec<_>>()
            .join(","),
        Ok(_) => String::new(),
        Err(err) => format!("ERROR {err}"),
    }
}

fn run(e: &mut Engine, sqls: &[&str]) {
    for sql in sqls {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
}

const TABLES: &[&str] = &[
    "CREATE SCHEMA s2",
    "CREATE TABLE t (v int, w text)",
    "CREATE TABLE s2.t (v int, w text)",
];

/// Made under `search_path = s2`: `t` is `s2.t` there.
const ROUTINES: &[(&str, &str)] = &[
    ("d1", "INSERT INTO public.t VALUES (7, 'x')"),
    ("d2", "INSERT INTO t VALUES (8)"),
    ("d4", "INSERT INTO public.t SELECT v, w FROM public.t"),
    ("d5", "UPDATE t SET v = 9 WHERE v = 8"),
    (
        "d6",
        "DELETE FROM public.t WHERE v = 0; DELETE FROM t WHERE v = 0",
    ),
];

fn made() -> Engine {
    let mut e = Engine::new();
    run(&mut e, TABLES);
    run(&mut e, &["SET search_path = s2"]);
    for (f, body) in ROUTINES {
        let create = format!(
            "CREATE FUNCTION public.{f}() RETURNS void LANGUAGE sql BEGIN ATOMIC {body}; END"
        );
        run(&mut e, &[create.as_str()]);
    }
    run(&mut e, &["RESET search_path"]);
    e
}

/// Call each routine in turn and read both tables, as PostgreSQL leaves
/// them: d1 and d4 write `public.t`, d2 and d5 `s2.t`, d6 each its own.
fn rows_written(e: &mut Engine) -> String {
    run(
        e,
        &[
            "SELECT public.d1()",
            "SELECT public.d2()",
            "SELECT public.d4()",
            "SELECT public.d5()",
            "INSERT INTO public.t VALUES (0, 'p')",
            "INSERT INTO s2.t VALUES (0, 's')",
            "SELECT public.d6()",
        ],
    );
    one(
        e,
        "SELECT 'public' AS s, v, w FROM public.t UNION ALL \
         SELECT 's2', v, w FROM s2.t ORDER BY 1, 2, 3",
    )
}

const ROWS: &str = "public|7|x,public|7|x,s2|9|NULL";

fn restores_under(path: &str) {
    let mut e = made();
    let mut restored = Engine::new();
    run(&mut restored, TABLES);
    let set = format!("SET search_path = {path}");
    for (f, _) in ROUTINES {
        run(&mut e, &[set.as_str()]);
        let def = one(
            &mut e,
            &format!("SELECT pg_catalog.pg_get_functiondef('public.{f}'::regproc)"),
        );
        run(&mut e, &["RESET search_path"]);
        run(
            &mut restored,
            &[set.as_str(), def.as_str(), "RESET search_path"],
        );
    }
    assert_eq!(rows_written(&mut e), ROWS, "made");
    assert_eq!(rows_written(&mut restored), ROWS, "restored under {path}");
}

/// Printed under `s2`, which reaches `s2.t` by `t`, each body restores
/// under `s2` to a routine writing the table it wrote.
#[test]
fn a_write_target_printed_under_another_path_restores() {
    restores_under("s2");
}

/// Printed as pg_dump prints it, under an empty path.
#[test]
fn a_write_target_printed_for_a_dump_restores() {
    restores_under("''");
}

/// Under `s2` a target in `s2` is written by its bare name, one in
/// `public` with its schema, as PostgreSQL writes them; SPG lays the
/// statement out on one line, without its column list.
#[test]
fn a_write_target_is_written_for_the_path() {
    let mut e = made();
    run(&mut e, &["SET search_path = s2"]);
    let body = |e: &mut Engine, f: &str| {
        one(
            e,
            &format!("SELECT pg_get_function_sqlbody('public.{f}'::regproc)"),
        )
    };
    assert_eq!(
        body(&mut e, "d1"),
        "BEGIN ATOMIC\n INSERT INTO public.t VALUES (7, 'x');\nEND"
    );
    assert_eq!(
        body(&mut e, "d2"),
        "BEGIN ATOMIC\n INSERT INTO t VALUES (8);\nEND"
    );
    assert_eq!(
        body(&mut e, "d5"),
        "BEGIN ATOMIC\n UPDATE t SET v = 9 WHERE (v = 8);\nEND"
    );
}
