//! ENABLE / DISABLE TRIGGER variants beyond ALL / <name>, as PostgreSQL
//! 18.6 reads them: `ENABLE TRIGGER USER` is every user trigger,
//! `ENABLE REPLICA | ALWAYS TRIGGER <name>` sets one trigger's firing, and
//! a REPLICA or ALWAYS after TRIGGER is a trigger's name.

use spg_engine::Engine;

fn engine_with_trigger() -> Engine {
    let mut e = Engine::new();
    e.execute("CREATE TABLE t (id INT)").unwrap();
    e.execute(
        "CREATE FUNCTION noop_fn() RETURNS TRIGGER AS $$ BEGIN RETURN NEW; END; $$ LANGUAGE plpgsql",
    )
    .unwrap();
    e.execute("CREATE TRIGGER ix_trg BEFORE INSERT ON t FOR EACH ROW EXECUTE FUNCTION noop_fn()")
        .unwrap();
    e
}

#[test]
fn enable_disable_trigger_user_accepted() {
    let mut e = engine_with_trigger();
    e.execute("ALTER TABLE t ENABLE TRIGGER USER").unwrap();
    e.execute("ALTER TABLE t DISABLE TRIGGER USER").unwrap();
}

#[test]
fn replica_and_always_after_trigger_are_trigger_names() {
    let mut e = engine_with_trigger();
    for (sql, name) in [
        ("ALTER TABLE t ENABLE TRIGGER REPLICA", "replica"),
        ("ALTER TABLE t DISABLE TRIGGER always", "always"),
        ("ALTER TABLE t ENABLE REPLICA TRIGGER nosuch", "nosuch"),
    ] {
        let err = e.execute(sql).unwrap_err();
        let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
        assert_eq!(
            (code.as_ref(), msg.as_str()),
            (
                "42704",
                format!("trigger \"{name}\" for table \"t\" does not exist").as_str()
            ),
            "{sql}"
        );
    }
}

#[test]
fn enable_replica_trigger_named_accepted() {
    let mut e = engine_with_trigger();
    e.execute("ALTER TABLE t ENABLE REPLICA TRIGGER ix_trg")
        .unwrap();
    e.execute("ALTER TABLE t ENABLE ALWAYS TRIGGER ix_trg")
        .unwrap();
    e.execute("ALTER TABLE t DISABLE TRIGGER ix_trg").unwrap();
}

#[test]
fn enable_disable_trigger_all_still_works() {
    // Regression guard for the existing ALL / <name> path.
    let mut e = engine_with_trigger();
    e.execute("ALTER TABLE t DISABLE TRIGGER ALL").unwrap();
    e.execute("ALTER TABLE t ENABLE TRIGGER ALL").unwrap();
    e.execute("ALTER TABLE t DISABLE TRIGGER ix_trg").unwrap();
    e.execute("ALTER TABLE t ENABLE TRIGGER ix_trg").unwrap();
}
