//! A statement a release before 9.2.0 logged reads a bare built-in type
//! name as the built-in, whatever user type the search path lists before
//! `pg_catalog`; this release's own statements read it as PostgreSQL 18.6
//! does, as the user type.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

const COLUMN_SCHEMA: &str = "SELECT n.nspname FROM pg_attribute a \
     JOIN pg_type ty ON ty.oid = a.atttypid JOIN pg_namespace n ON n.oid = ty.typnamespace \
     WHERE a.attrelid = 'public.{t}'::regclass AND a.attname = 'c'";

#[test]
fn an_older_release_log_reads_a_shadowed_type_name_as_the_built_in() {
    let mut e = Engine::new();
    for sql in [
        "CREATE SCHEMA s",
        "CREATE TYPE s.text AS ENUM ('a')",
        "SET search_path = s, pg_catalog",
    ] {
        e.execute(sql).unwrap();
    }
    e.replay_as_older_release(true);
    let older = spg_engine::replaying_committed(|| run(&mut e, "CREATE TABLE public.t (c text)"));
    e.replay_as_older_release(false);
    assert!(!older.starts_with("ERROR"), "{older}");
    e.execute("CREATE TABLE public.u (c text)").unwrap();
    let schema = |e: &mut Engine, t: &str| run(e, &COLUMN_SCHEMA.replace("{t}", t));
    assert_eq!(schema(&mut e, "t"), "pg_catalog");
    assert_eq!(schema(&mut e, "u"), "s");
    assert!(!run(&mut e, "INSERT INTO public.t VALUES ('b')").starts_with("ERROR"));
}
