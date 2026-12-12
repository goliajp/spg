//! 9.2.0 — statement triggers and transition tables fire on the table the
//! statement bound when it started.
//!
//! A BEFORE row trigger that moves the search path to a schema holding a
//! same-named table left the AFTER statement triggers looking the bare
//! name up again: `INSERT INTO d` fired the other table's triggers, and
//! its transition table saw none of the rows. PostgreSQL 18.6 fires the
//! target's own triggers; expected values are its answers.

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

const LOGGED: &str = "SELECT string_agg(msg, ' | ' ORDER BY n) FROM public.lg";

const MOVE_TO_S3: &str = "CREATE FUNCTION mv() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN \
     PERFORM set_config('search_path','s3',true); \
     IF TG_OP = 'DELETE' THEN RETURN OLD; END IF; RETURN NEW; END$$";

const LOG: &str = "CREATE FUNCTION lg() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN \
     INSERT INTO public.lg (msg) VALUES (TG_NAME||' '||TG_TABLE_SCHEMA||'.'||TG_TABLE_NAME\
     ||' '||TG_WHEN||' '||TG_OP); RETURN NULL; END$$";

fn transition_log(func: &str, table: &str, word: &str) -> String {
    format!(
        "CREATE FUNCTION {func}() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN \
         INSERT INTO public.lg (msg) SELECT TG_NAME||' '||TG_TABLE_SCHEMA||'.'||TG_TABLE_NAME\
         ||' '||TG_LEVEL||' {word} '||coalesce(string_agg(id::text, ',' ORDER BY id), '-') \
         FROM {table}; RETURN NULL; END$$"
    )
}

fn setup(e: &mut Engine, sqls: &[&str]) {
    for sql in [
        "CREATE SCHEMA s3",
        "CREATE TABLE public.d (id int)",
        "CREATE TABLE s3.d (id int)",
        "CREATE TABLE public.lg (n serial, msg text)",
        MOVE_TO_S3,
    ]
    .into_iter()
    .chain(sqls.iter().copied())
    {
        run(e, sql);
    }
    for sql in [
        "CREATE TRIGGER mv BEFORE INSERT OR UPDATE OR DELETE ON public.d \
         FOR EACH ROW EXECUTE FUNCTION mv()",
        "INSERT INTO public.d VALUES (1),(2),(3)",
        "INSERT INTO s3.d VALUES (7),(8),(9)",
        "DELETE FROM public.lg",
    ] {
        run(e, sql);
    }
}

fn in_block(e: &mut Engine, sql: &str) -> String {
    run(e, "BEGIN");
    run(e, sql);
    let out = run(e, LOGGED);
    run(e, "ROLLBACK");
    out
}

#[test]
fn a_moved_path_fires_the_bound_tables_statement_triggers() {
    let mut e = Engine::new();
    setup(
        &mut e,
        &[
            LOG,
            "CREATE TRIGGER la AFTER INSERT OR UPDATE OR DELETE ON public.d \
             FOR EACH STATEMENT EXECUTE FUNCTION lg()",
            "CREATE TRIGGER lab BEFORE INSERT OR UPDATE OR DELETE ON public.d \
             FOR EACH STATEMENT EXECUTE FUNCTION lg()",
            "CREATE TRIGGER lb AFTER INSERT OR UPDATE OR DELETE ON s3.d \
             FOR EACH STATEMENT EXECUTE FUNCTION lg()",
            "CREATE TRIGGER lbb BEFORE INSERT OR UPDATE OR DELETE ON s3.d \
             FOR EACH STATEMENT EXECUTE FUNCTION lg()",
        ],
    );
    assert_eq!(
        in_block(&mut e, "INSERT INTO d VALUES (4),(5)"),
        "lab public.d BEFORE INSERT | la public.d AFTER INSERT"
    );
    assert_eq!(
        in_block(&mut e, "UPDATE d SET id = id + 10"),
        "lab public.d BEFORE UPDATE | la public.d AFTER UPDATE"
    );
    assert_eq!(
        in_block(&mut e, "DELETE FROM d"),
        "lab public.d BEFORE DELETE | la public.d AFTER DELETE"
    );
    // outside a block the moved path lasts until the statement ends
    run(&mut e, "INSERT INTO d VALUES (4),(5)");
    assert_eq!(
        run(&mut e, LOGGED),
        "lab public.d BEFORE INSERT | la public.d AFTER INSERT"
    );
    assert_eq!(run(&mut e, "SHOW search_path"), "\"$user\", public");
}

#[test]
fn a_moved_path_fills_the_bound_tables_transition_tables() {
    let mut e = Engine::new();
    let (ln, lo) = (
        transition_log("ln", "nt", "new"),
        transition_log("lo", "ot", "old"),
    );
    setup(
        &mut e,
        &[
            &ln,
            &lo,
            "CREATE TRIGGER ia AFTER INSERT ON public.d REFERENCING NEW TABLE AS nt \
             FOR EACH STATEMENT EXECUTE FUNCTION ln()",
            "CREATE TRIGGER ir AFTER INSERT ON public.d REFERENCING NEW TABLE AS nt \
             FOR EACH ROW EXECUTE FUNCTION ln()",
            "CREATE TRIGGER ua AFTER UPDATE ON public.d REFERENCING NEW TABLE AS nt \
             FOR EACH STATEMENT EXECUTE FUNCTION ln()",
            "CREATE TRIGGER da AFTER DELETE ON public.d REFERENCING OLD TABLE AS ot \
             FOR EACH STATEMENT EXECUTE FUNCTION lo()",
            "CREATE TRIGGER ib AFTER INSERT ON s3.d REFERENCING NEW TABLE AS nt \
             FOR EACH STATEMENT EXECUTE FUNCTION ln()",
            "CREATE TRIGGER ub AFTER UPDATE ON s3.d REFERENCING NEW TABLE AS nt \
             FOR EACH STATEMENT EXECUTE FUNCTION ln()",
            "CREATE TRIGGER db AFTER DELETE ON s3.d REFERENCING OLD TABLE AS ot \
             FOR EACH STATEMENT EXECUTE FUNCTION lo()",
        ],
    );
    assert_eq!(
        in_block(&mut e, "INSERT INTO d VALUES (4),(5)"),
        "ir public.d ROW new 4,5 | ir public.d ROW new 4,5 | ia public.d STATEMENT new 4,5"
    );
    assert_eq!(
        in_block(&mut e, "UPDATE d SET id = id + 10"),
        "ua public.d STATEMENT new 11,12,13"
    );
    assert_eq!(
        in_block(&mut e, "DELETE FROM d"),
        "da public.d STATEMENT old 1,2,3"
    );
}

#[test]
fn a_bare_name_in_another_schema_fires_its_own_triggers() {
    let mut e = Engine::new();
    let ln = transition_log("ln", "nt", "new");
    for sql in [
        "CREATE SCHEMA s2",
        "CREATE TABLE s2.u (id int)",
        "CREATE TABLE public.u (id int)",
        "CREATE TABLE public.lg (n serial, msg text)",
        "CREATE FUNCTION mvp() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN \
         PERFORM set_config('search_path','public',true); \
         IF TG_OP = 'DELETE' THEN RETURN OLD; END IF; RETURN NEW; END$$",
        LOG,
        &ln,
        "CREATE TRIGGER sa AFTER INSERT OR DELETE ON s2.u FOR EACH STATEMENT EXECUTE FUNCTION lg()",
        "CREATE TRIGGER sb BEFORE INSERT OR DELETE ON s2.u FOR EACH STATEMENT EXECUTE FUNCTION lg()",
        "CREATE TRIGGER st AFTER INSERT ON s2.u REFERENCING NEW TABLE AS nt \
         FOR EACH STATEMENT EXECUTE FUNCTION ln()",
        "CREATE TRIGGER pa AFTER INSERT OR DELETE ON public.u FOR EACH STATEMENT EXECUTE FUNCTION lg()",
        "CREATE TRIGGER pb BEFORE INSERT OR DELETE ON public.u FOR EACH STATEMENT EXECUTE FUNCTION lg()",
        "CREATE TRIGGER pt AFTER INSERT ON public.u REFERENCING NEW TABLE AS nt \
         FOR EACH STATEMENT EXECUTE FUNCTION ln()",
        "CREATE TRIGGER mv BEFORE INSERT OR DELETE ON s2.u FOR EACH ROW EXECUTE FUNCTION mvp()",
        "SET search_path = s2, public",
    ] {
        run(&mut e, sql);
    }
    run(&mut e, "BEGIN");
    run(&mut e, "INSERT INTO u VALUES (4),(5)");
    assert_eq!(
        run(&mut e, LOGGED),
        "sb s2.u BEFORE INSERT | sa s2.u AFTER INSERT | st s2.u STATEMENT new 4,5"
    );
    run(&mut e, "ROLLBACK");
}

#[test]
fn a_nested_statement_firing_nothing_keeps_its_rows_out() {
    let mut e = Engine::new();
    let ln = transition_log("ln", "nt", "new");
    for sql in [
        "CREATE SCHEMA s3",
        "CREATE TABLE public.d (id int)",
        "CREATE TABLE s3.d (id int)",
        "CREATE TABLE public.lg (n serial, msg text)",
        "CREATE FUNCTION mvn() RETURNS trigger LANGUAGE plpgsql AS $$DECLARE n int; BEGIN \
         IF NEW.id < 100 THEN PERFORM set_config('search_path','s3',true); \
         EXECUTE 'WITH w AS (INSERT INTO d VALUES (100) RETURNING id) \
         SELECT count(*) FROM w' INTO n; \
         END IF; RETURN NEW; END$$",
        &ln,
        "CREATE TRIGGER mv BEFORE INSERT ON public.d FOR EACH ROW EXECUTE FUNCTION mvn()",
        "CREATE TRIGGER ia AFTER INSERT ON public.d REFERENCING NEW TABLE AS nt \
         FOR EACH STATEMENT EXECUTE FUNCTION ln()",
    ] {
        run(&mut e, sql);
    }
    run(&mut e, "BEGIN");
    run(&mut e, "INSERT INTO d VALUES (4)");
    assert_eq!(run(&mut e, LOGGED), "ia public.d STATEMENT new 4");
    run(&mut e, "ROLLBACK");
}

#[test]
fn a_truncate_its_before_trigger_moved_fires_the_bound_table() {
    let mut e = Engine::new();
    for sql in [
        "CREATE SCHEMA s3",
        "CREATE TABLE public.d (id int)",
        "CREATE TABLE s3.d (id int)",
        "CREATE TABLE public.lg (n serial, msg text)",
        LOG,
        "CREATE FUNCTION mvs() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN \
         EXECUTE 'SET LOCAL search_path = public'; INSERT INTO public.lg (msg) \
         VALUES (TG_NAME||' '||TG_TABLE_SCHEMA||'.'||TG_TABLE_NAME||' '||TG_WHEN||' '||TG_OP); \
         RETURN NULL; END$$",
        "CREATE TRIGGER pb BEFORE TRUNCATE ON public.d FOR EACH STATEMENT EXECUTE FUNCTION lg()",
        "CREATE TRIGGER pa AFTER TRUNCATE ON public.d FOR EACH STATEMENT EXECUTE FUNCTION lg()",
        "CREATE TRIGGER sb BEFORE TRUNCATE ON s3.d FOR EACH STATEMENT EXECUTE FUNCTION mvs()",
        "CREATE TRIGGER sa AFTER TRUNCATE ON s3.d FOR EACH STATEMENT EXECUTE FUNCTION lg()",
        "SET search_path = s3, public",
        "BEGIN",
        "TRUNCATE d",
    ] {
        run(&mut e, sql);
    }
    assert_eq!(run(&mut e, "SHOW search_path"), "public");
    assert_eq!(
        run(&mut e, LOGGED),
        "sb s3.d BEFORE TRUNCATE | sa s3.d AFTER TRUNCATE"
    );
}

#[test]
fn a_cascade_after_a_moved_path_fires_the_bound_child() {
    let mut e = Engine::new();
    for sql in [
        "CREATE SCHEMA s3",
        "CREATE TABLE public.p (id int PRIMARY KEY)",
        "CREATE TABLE public.c (id int, pid int REFERENCES public.p ON DELETE CASCADE)",
        "CREATE TABLE s3.p (id int PRIMARY KEY)",
        "CREATE TABLE s3.c (id int, pid int REFERENCES s3.p ON DELETE CASCADE)",
        "CREATE TABLE public.lg (n serial, msg text)",
        MOVE_TO_S3,
        LOG,
        "CREATE TRIGGER mv BEFORE DELETE ON public.p FOR EACH ROW EXECUTE FUNCTION mv()",
        "CREATE TRIGGER pa AFTER DELETE ON public.p FOR EACH STATEMENT EXECUTE FUNCTION lg()",
        "CREATE TRIGGER cb BEFORE DELETE ON public.c FOR EACH STATEMENT EXECUTE FUNCTION lg()",
        "CREATE TRIGGER scb BEFORE DELETE ON s3.c FOR EACH STATEMENT EXECUTE FUNCTION lg()",
        "CREATE TRIGGER ca AFTER DELETE ON public.c FOR EACH STATEMENT EXECUTE FUNCTION lg()",
        "CREATE TRIGGER sa AFTER DELETE ON s3.p FOR EACH STATEMENT EXECUTE FUNCTION lg()",
        "CREATE TRIGGER sca AFTER DELETE ON s3.c FOR EACH STATEMENT EXECUTE FUNCTION lg()",
        "INSERT INTO public.p VALUES (1),(2)",
        "INSERT INTO public.c VALUES (10,1),(20,2),(30,2)",
        "INSERT INTO s3.p VALUES (1),(2)",
        "INSERT INTO s3.c VALUES (70,1),(80,2)",
    ] {
        run(&mut e, sql);
    }
    run(&mut e, "BEGIN");
    run(&mut e, "DELETE FROM p WHERE id = 2");
    let fired = "cb public.c BEFORE DELETE | pa public.p AFTER DELETE | ca public.c AFTER DELETE";
    assert_eq!(run(&mut e, LOGGED), fired);
    run(&mut e, "ROLLBACK");
    run(&mut e, "DELETE FROM p");
    assert_eq!(run(&mut e, LOGGED), fired);
}

#[test]
fn a_qualified_truncate_fires_the_named_tables_triggers() {
    let mut e = Engine::new();
    for sql in [
        "CREATE SCHEMA s3",
        "CREATE TABLE public.d (id int)",
        "CREATE TABLE s3.d (id int)",
        "CREATE TABLE public.lg (n serial, msg text)",
        LOG,
        "CREATE TRIGGER pb BEFORE TRUNCATE ON public.d FOR EACH STATEMENT EXECUTE FUNCTION lg()",
        "CREATE TRIGGER pa AFTER TRUNCATE ON public.d FOR EACH STATEMENT EXECUTE FUNCTION lg()",
        "CREATE TRIGGER sb BEFORE TRUNCATE ON s3.d FOR EACH STATEMENT EXECUTE FUNCTION lg()",
        "CREATE TRIGGER sa AFTER TRUNCATE ON s3.d FOR EACH STATEMENT EXECUTE FUNCTION lg()",
        "INSERT INTO public.d VALUES (1),(2),(3)",
        "INSERT INTO s3.d VALUES (7),(8)",
        "SET search_path = s3, public",
    ] {
        run(&mut e, sql);
    }
    let fired = "pb public.d BEFORE TRUNCATE | pa public.d AFTER TRUNCATE";
    let counts = "SELECT (SELECT count(*) FROM public.d), (SELECT count(*) FROM s3.d)";
    run(&mut e, "BEGIN");
    run(&mut e, "TRUNCATE public.d");
    assert_eq!(run(&mut e, LOGGED), fired);
    assert_eq!(run(&mut e, counts), "0|2");
    run(&mut e, "ROLLBACK");
    run(&mut e, "TRUNCATE public.d");
    assert_eq!(run(&mut e, LOGGED), fired);
    assert_eq!(run(&mut e, counts), "0|2");
}

#[test]
fn a_cascade_child_keeps_its_old_rows_after_the_parent_trigger_moved_the_path() {
    let mut e = Engine::new();
    let lo = transition_log("lo", "ot", "old");
    for sql in [
        "CREATE SCHEMA s3",
        "CREATE TABLE public.p (id int PRIMARY KEY)",
        "CREATE TABLE public.c (id int, pid int REFERENCES public.p ON DELETE CASCADE)",
        "CREATE TABLE s3.p (id int PRIMARY KEY)",
        "CREATE TABLE s3.c (id int, pid int REFERENCES s3.p ON DELETE CASCADE)",
        "CREATE TABLE public.lg (n serial, msg text)",
        "CREATE FUNCTION mvs() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN \
         EXECUTE 'SET LOCAL search_path = s3'; INSERT INTO public.lg (msg) \
         VALUES (TG_NAME||' '||TG_TABLE_SCHEMA||'.'||TG_TABLE_NAME||' '||TG_WHEN||' '||TG_OP); \
         RETURN NULL; END$$",
        &lo,
        "CREATE TRIGGER pa AFTER DELETE ON public.p FOR EACH STATEMENT EXECUTE FUNCTION mvs()",
        "CREATE TRIGGER ca AFTER DELETE ON public.c REFERENCING OLD TABLE AS ot \
         FOR EACH STATEMENT EXECUTE FUNCTION lo()",
        "CREATE TRIGGER sca AFTER DELETE ON s3.c REFERENCING OLD TABLE AS ot \
         FOR EACH STATEMENT EXECUTE FUNCTION lo()",
        "INSERT INTO public.p VALUES (1),(2)",
        "INSERT INTO public.c VALUES (10,1),(20,2),(30,2)",
        "INSERT INTO s3.p VALUES (1),(2)",
        "INSERT INTO s3.c VALUES (70,1),(80,2)",
    ] {
        run(&mut e, sql);
    }
    let fired = "pa public.p AFTER DELETE | ca public.c STATEMENT old 20,30";
    run(&mut e, "BEGIN");
    run(&mut e, "DELETE FROM p WHERE id = 2");
    assert_eq!(run(&mut e, LOGGED), fired);
    assert_eq!(run(&mut e, "SHOW search_path"), "s3");
    run(&mut e, "ROLLBACK");
    run(&mut e, "DELETE FROM p WHERE id = 2");
    assert_eq!(run(&mut e, LOGGED), fired);
    assert_eq!(run(&mut e, "SHOW search_path"), "\"$user\", public");
}
