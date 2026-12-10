//! 9.2.0 — a column or view made under a search path where a user type
//! shadows a built-in name keeps that type after the database is opened
//! again, whether it comes back from the log or from a checkpoint: with
//! an enum `s.text` and `search_path = s, pg_catalog`, a column declared
//! `text` is `s.text` in PostgreSQL 18.6 for good; with a table `r.uuid`
//! and `search_path = r, pg_catalog`, a column declared `uuid` is that
//! table's row type.

use spg_embedded::{Database, Value};

const SCHEMA_OF: &str = "SELECT n.nspname FROM pg_attribute a \
     JOIN pg_type ty ON ty.oid = a.atttypid JOIN pg_namespace n ON n.oid = ty.typnamespace \
     WHERE a.attrelid = 'public.{r}'::regclass AND a.attname = '{c}'";

fn schema_of(db: &mut Database, rel: &str, col: &str) -> Vec<Vec<Value<'static>>> {
    db.query(&SCHEMA_OF.replace("{r}", rel).replace("{c}", col))
        .unwrap()
}

fn make(db: &mut Database) {
    for sql in [
        "CREATE SCHEMA s",
        "CREATE TYPE s.text AS ENUM ('a')",
        "SET search_path = s, pg_catalog, public",
        "CREATE TABLE public.t (a text)",
        "INSERT INTO public.t VALUES ('a')",
        "CREATE VIEW public.v AS SELECT 'a'::text AS x",
        // a table's row type shadows the same way
        "CREATE SCHEMA r",
        "CREATE TABLE r.uuid (x int)",
        "SET search_path = r, pg_catalog, public",
        "CREATE TABLE public.t2 (b uuid)",
        "INSERT INTO public.t2 VALUES ('(1)')",
        "SET search_path = \"$user\", public",
    ] {
        db.execute(sql).unwrap();
    }
}

fn check(db: &mut Database) {
    let s = vec![vec![Value::text("s")]];
    assert_eq!(schema_of(db, "t", "a"), s);
    assert_eq!(schema_of(db, "v", "x"), s);
    assert_eq!(schema_of(db, "t2", "b"), vec![vec![Value::text("r")]]);
    assert_eq!(
        db.query("SELECT (b).x FROM public.t2").unwrap(),
        vec![vec![Value::Int(1)]]
    );
    let err = db
        .execute("INSERT INTO public.t VALUES ('zz')")
        .unwrap_err();
    assert!(
        format!("{err}").contains("invalid input value for enum"),
        "{err}"
    );
}

#[test]
fn a_shadowed_type_column_and_view_keep_it_after_log_replay() {
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path().join("shadow.db");
    let mut db = Database::open_path(&path).unwrap();
    make(&mut db);
    check(&mut db);
    drop(db);
    let mut reopened = Database::open_path(&path).unwrap();
    check(&mut reopened);
}

#[test]
fn a_shadowed_type_column_and_view_keep_it_after_a_checkpoint() {
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path().join("shadow.db");
    let mut db = Database::open_path(&path).unwrap();
    make(&mut db);
    db.checkpoint().unwrap();
    drop(db);
    let mut reopened = Database::open_path(&path).unwrap();
    check(&mut reopened);
}
