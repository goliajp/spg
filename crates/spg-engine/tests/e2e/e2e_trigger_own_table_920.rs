//! 9.2.0 — a trigger and a rule belong to the table they were made on, not
//! to a table of that name a later search path reaches first.

use spg_engine::{Engine, QueryResult};

fn run(e: &mut Engine, sql: &str) {
    e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
}

fn log(e: &mut Engine) -> Vec<String> {
    let QueryResult::Rows { rows, .. } = e.execute("SELECT w FROM public.log ORDER BY w").unwrap()
    else {
        panic!("no rows");
    };
    (rows.iter())
        .map(|r| spg_engine::eval::value_to_text(&r.values[0]))
        .collect()
}

#[test]
fn a_namesake_ahead_on_the_path_does_not_take_the_trigger() {
    let mut e = Engine::new();
    for sql in [
        "CREATE SCHEMA sq",
        "CREATE TABLE log (w text)",
        "CREATE TABLE public.tq (a int)",
        "CREATE TABLE sq.tq (b int)",
        "CREATE FUNCTION tqf() RETURNS trigger LANGUAGE plpgsql AS \
         'begin insert into public.log values (tg_op || '':'' || NEW.a); return NEW; end'",
        "CREATE TRIGGER tqt AFTER INSERT OR UPDATE ON public.tq FOR EACH ROW EXECUTE FUNCTION tqf()",
        "CREATE RULE tqr AS ON DELETE TO public.tq DO ALSO INSERT INTO public.log VALUES ('rule')",
        "SET search_path = sq, public",
        "INSERT INTO sq.tq VALUES (1)",
        "UPDATE tq SET b = 2",
        "DELETE FROM tq",
    ] {
        run(&mut e, sql);
    }
    assert_eq!(log(&mut e), [""; 0]);
    for sql in [
        "INSERT INTO public.tq VALUES (1)",
        "UPDATE public.tq SET a = 2",
        "DELETE FROM public.tq",
    ] {
        run(&mut e, sql);
    }
    assert_eq!(log(&mut e), ["INSERT:1", "UPDATE:2", "rule"]);
}

/// A view written with its schema keeps its CHECK OPTION when the path
/// reaches another relation of its name first.
#[test]
fn a_hidden_view_is_held_to_its_check_option() {
    let mut e = Engine::new();
    for sql in [
        "CREATE SCHEMA sq",
        "CREATE TABLE b (a int)",
        "CREATE VIEW v1 AS SELECT a FROM b WHERE a > 0",
        "CREATE VIEW v2 AS SELECT * FROM v1 WITH CASCADED CHECK OPTION",
        "CREATE TABLE sq.v2 (a int)",
        "SET search_path = sq, public",
        "INSERT INTO public.v2 VALUES (1)",
    ] {
        run(&mut e, sql);
    }
    for sql in [
        "INSERT INTO public.v2 VALUES (-1)",
        "UPDATE public.v2 SET a = -1",
        "MERGE INTO public.v2 USING (VALUES (1)) q (i) ON v2.a = q.i \
         WHEN MATCHED THEN UPDATE SET a = -1",
    ] {
        let refused = e.execute(sql).map_err(|err| err.to_string());
        assert!(
            refused.as_ref().is_err_and(|m| m.contains("check option")),
            "{sql}: {refused:?}"
        );
    }
}
