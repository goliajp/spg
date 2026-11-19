//! 9.2.0 — a deferrable primary key or unique constraint has an internal
//! trigger in `pg_trigger`, as on PostgreSQL 18.6: `AFTER INSERT OR UPDATE
//! FOR EACH ROW` running `unique_key_recheck` (oid 1250), named
//! `PK_ConstraintTrigger_<oid>` or `Unique_ConstraintTrigger_<oid>`; it keeps
//! its oid when the key is renamed, goes with the key, and only a superuser
//! may switch it. Expected values are PostgreSQL 18.6's, with an oid in a
//! name compared as `N`.

use spg_engine::Engine;

use crate::e2e_fk_internal_triggers_920::run;

/// `PK_ConstraintTrigger_16396` as `PK_ConstraintTrigger_N`.
fn numbered_as_n(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("ConstraintTrigger_") {
        let (head, tail) = rest.split_at(i + "ConstraintTrigger_".len());
        out.push_str(head);
        out.push('N');
        rest = tail.trim_start_matches(|c: char| c.is_ascii_digit());
    }
    out.push_str(rest);
    out
}

#[test]
fn a_deferrable_key_has_a_recheck_trigger() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE d (a int PRIMARY KEY DEFERRABLE, b int UNIQUE DEFERRABLE INITIALLY DEFERRED, c int UNIQUE)",
        "CREATE TABLE d2 (x int, UNIQUE (x) DEFERRABLE)",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    for (sql, want) in [
        (
            "SELECT t.tgrelid::regclass, t.tgfoid::regproc, t.tgtype, t.tgenabled, t.tgisinternal, \
             t.tgconstrrelid, t.tgconstrindid::regclass, c.conname, t.tgdeferrable, \
             t.tginitdeferred, t.tgnargs, t.tgattr, t.tgargs, t.tgqual, t.tgparentid \
             FROM pg_trigger t LEFT JOIN pg_constraint c ON c.oid = t.tgconstraint \
             WHERE t.tgrelid IN ('d'::regclass, 'd2'::regclass) ORDER BY c.conname",
            "d2|unique_key_recheck|21|O|t|0|d2_x_key|d2_x_key|t|f|0||\\x||0\n\
             d|unique_key_recheck|21|O|t|0|d_b_key|d_b_key|t|t|0||\\x||0\n\
             d|unique_key_recheck|21|O|t|0|d_pkey|d_pkey|t|f|0||\\x||0",
        ),
        (
            "SELECT tgname FROM pg_trigger WHERE tgrelid = 'd'::regclass ORDER BY 1",
            "PK_ConstraintTrigger_N\nUnique_ConstraintTrigger_N",
        ),
        (
            "SELECT pg_get_triggerdef(oid) FROM pg_trigger WHERE tgrelid = 'd'::regclass ORDER BY 1",
            "CREATE CONSTRAINT TRIGGER \"PK_ConstraintTrigger_N\" AFTER INSERT OR UPDATE ON public.d \
             DEFERRABLE INITIALLY IMMEDIATE FOR EACH ROW EXECUTE FUNCTION unique_key_recheck()\n\
             CREATE CONSTRAINT TRIGGER \"Unique_ConstraintTrigger_N\" AFTER INSERT OR UPDATE ON public.d \
             DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION unique_key_recheck()",
        ),
        (
            "SELECT oid, proname, prorettype::regtype, pronargs, prosrc, prokind, provolatile, \
             proisstrict, prosecdef, proparallel, prolang FROM pg_proc WHERE proname = 'unique_key_recheck'",
            "1250|unique_key_recheck|trigger|0|unique_key_recheck|f|v|t|f|s|12",
        ),
    ] {
        assert_eq!(numbered_as_n(&run(&mut e, sql)), want, "{sql}");
    }
    assert_eq!(
        run(&mut e, "SELECT 'unique_key_recheck'::regproc::oid"),
        "1250"
    );
    let oid = run(
        &mut e,
        "SELECT t.oid FROM pg_trigger t JOIN pg_constraint c ON c.oid = t.tgconstraint WHERE c.conname = 'd_b_key'",
    );
    run(&mut e, "ALTER TABLE d RENAME CONSTRAINT d_b_key TO d_bk");
    assert_eq!(
        run(
            &mut e,
            "SELECT t.oid, t.tginitdeferred FROM pg_trigger t JOIN pg_constraint c ON c.oid = t.tgconstraint \
             WHERE c.conname = 'd_bk'"
        ),
        format!("{oid}|t")
    );
    run(&mut e, "ALTER TABLE d DROP CONSTRAINT d_bk");
    assert_eq!(
        numbered_as_n(&run(
            &mut e,
            "SELECT tgname FROM pg_trigger WHERE tgrelid = 'd'::regclass"
        )),
        "PK_ConstraintTrigger_N"
    );
}

#[test]
fn only_a_superuser_switches_a_recheck_trigger() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE pp (k int PRIMARY KEY)",
        "CREATE TABLE d (r int REFERENCES pp)",
        "ALTER TABLE d ADD PRIMARY KEY (r) DEFERRABLE",
        "CREATE ROLE bob",
        "ALTER TABLE d OWNER TO bob",
        "SET ROLE bob",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    // the first by name, though the key's triggers are numbered before it
    assert_eq!(
        numbered_as_n(&run(&mut e, "ALTER TABLE d DISABLE TRIGGER ALL")),
        "ERROR:  42501: permission denied: \"PK_ConstraintTrigger_N\" is a system trigger"
    );
    assert_eq!(run(&mut e, "ALTER TABLE d DISABLE TRIGGER USER"), "");
}
