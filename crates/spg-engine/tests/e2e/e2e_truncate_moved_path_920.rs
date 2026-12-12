//! 9.2.0 — TRUNCATE empties the tables its names reached when it started.
//!
//! A BEFORE TRUNCATE statement trigger that moved the search path to a
//! schema holding a same-named table left TRUNCATE looking the bare name
//! up again: `TRUNCATE d` fired public.d's triggers and then emptied s3.d.
//! PostgreSQL 18.6 empties public.d; expected values are its answers.

use spg_engine::{Engine, QueryResult};

fn run(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x:?}")) {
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
        _ => String::new(),
    }
}

/// Rows in public.d, s3.d, public.e, s3.e, public.p, public.c, s3.p, s3.c.
const COUNTS: &str = "SELECT (SELECT count(*) FROM public.d), (SELECT count(*) FROM s3.d), \
     (SELECT count(*) FROM public.e), (SELECT count(*) FROM s3.e), \
     (SELECT count(*) FROM public.p), (SELECT count(*) FROM public.c), \
     (SELECT count(*) FROM s3.p), (SELECT count(*) FROM s3.c)";

const FILLED: &str = "3|2|4|1|2|3|1|1";

/// `set` is the statement the BEFORE triggers on public.d and public.p run.
fn engine(set: &str) -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE SCHEMA s3",
        "CREATE TABLE public.d (id int)",
        "CREATE TABLE s3.d (id int)",
        "CREATE TABLE public.e (id int)",
        "CREATE TABLE s3.e (id int)",
        "CREATE TABLE public.p (id int PRIMARY KEY)",
        "CREATE TABLE public.c (id int, pid int REFERENCES public.p)",
        "CREATE TABLE s3.p (id int PRIMARY KEY)",
        "CREATE TABLE s3.c (id int, pid int REFERENCES s3.p)",
        &format!(
            "CREATE FUNCTION mv() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN \
             EXECUTE '{set}'; RETURN NULL; END$$"
        ),
        "CREATE TRIGGER db BEFORE TRUNCATE ON public.d FOR EACH STATEMENT EXECUTE FUNCTION mv()",
        "CREATE TRIGGER pb BEFORE TRUNCATE ON public.p FOR EACH STATEMENT EXECUTE FUNCTION mv()",
        "INSERT INTO public.d VALUES (1),(2),(3)",
        "INSERT INTO s3.d VALUES (7),(8)",
        "INSERT INTO public.e VALUES (1),(2),(3),(4)",
        "INSERT INTO s3.e VALUES (9)",
        "INSERT INTO public.p VALUES (1),(2)",
        "INSERT INTO public.c VALUES (10,1),(20,2),(30,2)",
        "INSERT INTO s3.p VALUES (1)",
        "INSERT INTO s3.c VALUES (70,1)",
    ] {
        run(&mut e, sql);
    }
    assert_eq!(run(&mut e, COUNTS), FILLED);
    e
}

/// The counts after `truncate` in a transaction block, which is then
/// rolled back.
fn in_block(e: &mut Engine, truncate: &str) -> String {
    run(e, "BEGIN");
    run(e, truncate);
    assert_eq!(run(e, "SHOW search_path"), "s3");
    let out = run(e, COUNTS);
    run(e, "ROLLBACK");
    assert_eq!(run(e, COUNTS), FILLED);
    out
}

#[test]
fn a_truncate_in_a_block_empties_the_bound_tables() {
    let mut e = engine("SET LOCAL search_path = s3");
    assert_eq!(in_block(&mut e, "TRUNCATE d"), "0|2|4|1|2|3|1|1");
    // e is named after d, whose trigger moved the path
    assert_eq!(in_block(&mut e, "TRUNCATE d, e"), "0|2|0|1|2|3|1|1");
    assert_eq!(in_block(&mut e, "TRUNCATE p CASCADE"), "3|2|4|1|0|0|1|1");
}

#[test]
fn a_truncate_outside_a_block_empties_the_bound_tables() {
    for (truncate, counts) in [
        ("TRUNCATE d", "0|2|4|1|2|3|1|1"),
        ("TRUNCATE d, e", "0|2|0|1|2|3|1|1"),
        ("TRUNCATE p CASCADE", "3|2|4|1|0|0|1|1"),
    ] {
        let mut e = engine("SET search_path = s3");
        run(&mut e, truncate);
        assert_eq!(run(&mut e, "SHOW search_path"), "s3", "{truncate}");
        assert_eq!(run(&mut e, COUNTS), counts, "{truncate}");
    }
}
